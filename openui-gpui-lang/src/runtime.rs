//! A running page (spec §5, §6): the state store, forms, actions and queries. Synchronous and
//! UI-free: every call returns the [`Effect`]s the host carries out (fetch a tool, wake later,
//! hand an event to the app, redraw), and the host answers fetches with [`Runtime::deliver`].

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use indexmap::IndexMap;

use crate::eval::{Eval, Host};
use crate::js;
use crate::library::Library;
use crate::parse::Parsed;
use crate::problem::{Problem, Source};
use crate::value::{Element, Map, Node, Plan, Step, Value};

/// A custom library function registered with [`Runtime`] (`@MyFunc(...)`).
pub type LibFn = Arc<dyn Fn(&Map) -> Result<Value, String> + Send + Sync>;

/// What the host does next.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Call `tool` with `args`, then [`Runtime::deliver`] with `id`.
    Fetch { id: u64, statement: String, tool: String, args: Value, mutation: bool },
    /// Call [`Runtime::tick`] at this time (a query's refresh is due).
    Wake { at_ms: u64 },
    /// An action reached the host (spec §6.3).
    Event(Event),
    /// What the page shows changed.
    Redraw,
}

/// A host event: `continue_conversation`, `open_url`, or a library action's name.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub kind: String,
    pub params: Map,
    pub message: String,
    pub form_state: Value,
    pub form_name: Option<String>,
}

/// Where the reply that writes the page stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    /// Still arriving: queries wait for it to end.
    Streaming,
    /// Ended: queries run.
    Ended,
    /// Cut short (the person cancelled, the connection dropped, a length limit): the page stays
    /// as far as it got, pending values included, and its queries never run, since the reply
    /// didn't finish writing them. Actions still run.
    Stopped,
}

/// Why a fetch failed.
#[derive(Clone, Debug, PartialEq)]
pub enum ToolError {
    NotFound { tools: Vec<String> },
    Failed(String),
}

/// A query result read earlier and kept with the page: what was asked, when, and the answer.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedRead {
    pub args: Value,
    pub at_ms: u64,
    pub value: Value,
}

/// The state store (spec §5.1): a flat map; a value still at its declared default may be
/// replaced by a later parse, one the person changed never is.
#[derive(Clone, Debug, Default)]
pub struct Store {
    values: IndexMap<String, Value>,
    pristine: HashSet<String>,
}

impl Store {
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.values.get(name)
    }

    pub fn is_pristine(&self, name: &str) -> bool {
        self.pristine.contains(name)
    }

    /// Returns whether the value changed.
    pub fn set(&mut self, name: &str, value: Value, pristine: bool) -> bool {
        if pristine {
            self.pristine.insert(name.to_string());
        } else {
            self.pristine.remove(name);
        }
        if self.values.get(name) == Some(&value) {
            return false;
        }
        self.values.insert(name.to_string(), value);
        true
    }

    /// Defaults fill what is unset or still pristine; `persisted` wins over both. Keys never go.
    pub fn initialize(&mut self, defaults: &Map, persisted: &Map) -> bool {
        let mut changed = false;
        for (k, v) in persisted {
            self.pristine.remove(k);
            if self.values.get(k) != Some(v) {
                self.values.insert(k.clone(), v.clone());
                changed = true;
            }
        }
        for (k, v) in defaults {
            match self.values.get(k) {
                None => {
                    self.values.insert(k.clone(), v.clone());
                    self.pristine.insert(k.clone());
                    changed = true;
                }
                Some(cur) if self.pristine.contains(k) && cur != v => {
                    self.values.insert(k.clone(), v.clone());
                    changed = true;
                }
                _ => {}
            }
        }
        changed
    }

    pub fn snapshot(&self) -> Map {
        self.values.clone()
    }

    /// What the person changed (not at a declared default), to keep with the page.
    pub fn changed(&self) -> Map {
        self.values.iter().filter(|(k, _)| !self.pristine.contains(*k)).map(|(k, v)| (k.clone(), v.clone())).collect()
    }
}

#[derive(Clone, Debug, Default)]
struct QueryState {
    /// The latest result, the args it answered, and when it came.
    result: Option<(Value, String, u64)>,
    /// The key (tool + canonical args) of the last fetch asked for.
    asked: Option<String>,
    in_flight: Option<u64>,
    /// True once at least one fetch has completed (or been satisfied from cache).
    ever_fetched: bool,
    /// Waiting on an upstream query in `waits_for` that has not resolved or errored yet.
    waiting: bool,
    error: Option<Problem>,
    next_refresh_ms: Option<u64>,
}

#[derive(Clone, Debug)]
enum MutationStatus {
    Idle,
    Loading(u64),
    Success(Value),
    Error(Problem),
}

/// A plan waiting on a mutation it ran.
struct Waiting {
    rest: Vec<Step>,
    form: Option<String>,
}

pub struct Runtime {
    lib: Arc<Library>,
    parsed: Parsed,
    store: Store,
    queries: IndexMap<String, QueryState>,
    mutations: IndexMap<String, MutationStatus>,
    saved: IndexMap<String, SavedRead>,
    functions: HashMap<String, LibFn>,
    reply: Reply,
    next_id: u64,
    waiting: HashMap<u64, Waiting>,
    /// The shortest refresh interval honoured.
    pub min_refresh_ms: u64,
    now_ms: u64,
}

impl Runtime {
    pub fn new(lib: Arc<Library>) -> Runtime {
        Runtime {
            lib,
            parsed: Parsed::default(),
            store: Store::default(),
            queries: IndexMap::new(),
            mutations: IndexMap::new(),
            saved: IndexMap::new(),
            functions: HashMap::new(),
            reply: Reply::Streaming,
            next_id: 0,
            waiting: HashMap::new(),
            min_refresh_ms: 0,
            now_ms: 0,
        }
    }

    /// Registers a custom library function (`@Name(...)`) on this runtime.
    pub fn with_function(
        mut self,
        name: impl Into<String>,
        f: impl Fn(&Map) -> Result<Value, String> + Send + Sync + 'static,
    ) -> Self {
        self.register_function(name, f);
        self
    }

    /// Registers or replaces a custom library function (`@Name(...)`).
    pub fn register_function(
        &mut self,
        name: impl Into<String>,
        f: impl Fn(&Map) -> Result<Value, String> + Send + Sync + 'static,
    ) {
        self.functions.insert(name.into(), Arc::new(f));
    }

    /// Registers a pre-wrapped custom library function (`@Name(...)`).
    pub fn register_function_arc(&mut self, name: impl Into<String>, f: LibFn) {
        self.functions.insert(name.into(), f);
    }

    pub fn library(&self) -> &Library {
        &self.lib
    }

    pub fn parsed(&self) -> &Parsed {
        &self.parsed
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Restores what a stored page kept: state the person set, and saved query results.
    pub fn restore(&mut self, state: &Map, saved: IndexMap<String, SavedRead>) {
        self.store.initialize(&Map::new(), state);
        self.saved = saved;
    }

    /// Query results read this time (or saved before), to keep with the page.
    pub fn saved(&self) -> IndexMap<String, SavedRead> {
        let mut out = self.saved.clone();
        for (id, q) in &self.queries {
            if let Some((value, args, at_ms)) = &q.result {
                let args = serde_json::from_str::<serde_json::Value>(args)
                    .map(|j| Value::from_json(&j))
                    .unwrap_or(Value::Null);
                out.insert(id.clone(), SavedRead { args, at_ms: *at_ms, value: value.clone() });
            }
        }
        out
    }

    /// A new parse of the program, and where its reply stands. For [`Reply::Ended`], pass a
    /// complete parse (no pending values); for [`Reply::Stopped`], the last streaming parse, so
    /// the page keeps what arrived (its pending values draw as nothing). Only an ended reply
    /// runs queries.
    pub fn set_program(&mut self, parsed: Parsed, reply: Reply) -> Vec<Effect> {
        self.store.initialize(&parsed.state, &Map::new());
        self.queries.retain(|id, _| parsed.queries.iter().any(|q| q.id == *id));
        for q in &parsed.queries {
            self.queries.entry(q.id.clone()).or_default();
        }
        self.mutations.retain(|id, _| parsed.mutations.iter().any(|m| m.id == *id));
        for m in &parsed.mutations {
            self.mutations.entry(m.id.clone()).or_insert(MutationStatus::Idle);
        }
        self.parsed = parsed;
        self.reply = reply;
        let mut out = vec![Effect::Redraw];
        out.extend(self.run_queries(&HashSet::new()));
        out
    }

    fn cycle_members(&self) -> HashSet<String> {
        self.parsed.cycles.iter().cloned().collect()
    }

    /// Fetches every query whose tool or args changed, or that `force` names.
    fn run_queries(&mut self, force: &HashSet<String>) -> Vec<Effect> {
        if self.reply != Reply::Ended {
            for q in self.queries.values_mut() {
                q.waiting = false;
            }
            return Vec::new();
        }
        let blocked = self.cycle_members();
        let mut out = Vec::new();
        let infos = self.parsed.queries.clone();
        let mut started_this_pass: HashMap<String, u64> = HashMap::new();
        let mut pass = 0;
        loop {
            pass += 1;
            let mut copied_any = false;
            for q in &infos {
                if blocked.contains(&q.id) {
                    if let Some(s) = self.queries.get_mut(&q.id) {
                        s.waiting = false;
                    }
                    continue;
                }
                // A query reading another waits for that one's result.
                let missing_dep = q
                    .waits_for
                    .iter()
                    .any(|w| blocked.contains(w) || self.queries.get(w).is_none_or(|s| s.result.is_none()));
                if missing_dep {
                    let still_waiting = !q
                        .waits_for
                        .iter()
                        .any(|w| blocked.contains(w) || self.queries.get(w).is_some_and(|s| s.error.is_some()));
                    self.queries.entry(q.id.clone()).or_default().waiting = still_waiting;
                    continue;
                }
                self.queries.entry(q.id.clone()).or_default().waiting = false;
                let (tool, args) = {
                    let host = Page(self);
                    let ev = Eval::new(&self.lib, &host);
                    let tool = q.tool.as_ref().map_or(Value::Null, |t| ev.eval(t, false));
                    let args = q.args.as_ref().map_or(Value::Map(Map::new()), |a| ev.eval(a, false));
                    (tool, args)
                };
                let tool = match tool {
                    Value::Str(s) => s,
                    Value::Null => continue,
                    v => js::to_string(&v),
                };
                let key = format!("{tool}\u{0}{}", canonical_json(&args));
                let forced = force.contains(&q.id);
                if self.queries.get(&q.id).is_some_and(|s| s.asked.as_deref() == Some(&key)) && !forced {
                    continue;
                }
                // Deduplicate against a fetch already started in this pass for the same key.
                if let Some(&id) = started_this_pass.get(&key) {
                    let state = self.queries.entry(q.id.clone()).or_default();
                    state.asked = Some(key);
                    state.in_flight = Some(id);
                    state.error = None;
                    continue;
                }
                if !forced {
                    // Deduplicate against an existing in-flight fetch for the same key.
                    let existing_in_flight = self
                        .queries
                        .iter()
                        .find(|(id, s)| *id != &q.id && s.asked.as_deref() == Some(&key) && s.in_flight.is_some())
                        .and_then(|(_, s)| s.in_flight);
                    if let Some(id) = existing_in_flight {
                        let state = self.queries.entry(q.id.clone()).or_default();
                        state.asked = Some(key);
                        state.in_flight = Some(id);
                        state.error = None;
                        continue;
                    }
                    // Reuse a result another query holds for the same key. Only a settled one
                    // answers `asked`: after a failed or pending refetch its result is still the
                    // previous args' answer.
                    let existing_result = self
                        .queries
                        .iter()
                        .find(|(id, s)| {
                            *id != &q.id
                                && s.asked.as_deref() == Some(&key)
                                && s.in_flight.is_none()
                                && s.error.is_none()
                                && s.result.is_some()
                        })
                        .and_then(|(_, s)| s.result.clone());
                    if let Some(cached) = existing_result {
                        let refresh = self.refresh_ms(&q.id);
                        let state = self.queries.entry(q.id.clone()).or_default();
                        state.asked = Some(key);
                        state.in_flight = None;
                        state.result = Some(cached);
                        state.ever_fetched = true;
                        state.error = None;
                        state.next_refresh_ms = refresh.map(|r| self.now_ms + r);
                        out.push(Effect::Redraw);
                        copied_any = true;
                        continue;
                    }
                }
                self.next_id += 1;
                let id = self.next_id;
                started_this_pass.insert(key.clone(), id);
                let state = self.queries.entry(q.id.clone()).or_default();
                state.asked = Some(key);
                state.in_flight = Some(id);
                out.push(Effect::Fetch { id, statement: q.id.clone(), tool, args, mutation: false });
            }
            if !copied_any || pass >= infos.len().max(1) {
                break;
            }
        }
        out
    }

    /// A fetch came back.
    pub fn deliver(&mut self, id: u64, result: Result<Value, ToolError>, now_ms: u64) -> Vec<Effect> {
        self.now_ms = now_ms;
        if let Some((name, _)) =
            self.mutations.iter().find(|(_, s)| matches!(s, MutationStatus::Loading(i) if *i == id))
        {
            let name = name.clone();
            let ok = result.is_ok();
            let status = match result {
                Ok(v) => MutationStatus::Success(v),
                Err(e) => MutationStatus::Error(self.tool_problem(&name, e, Source::Mutation)),
            };
            self.mutations.insert(name, status);
            let mut out = vec![Effect::Redraw];
            if let Some(w) = self.waiting.remove(&id)
                && ok
            {
                out.extend(self.run_steps(w.rest, w.form));
            }
            return out;
        }
        let matching: Vec<String> =
            self.queries.iter().filter(|(_, s)| s.in_flight == Some(id)).map(|(name, _)| name.clone()).collect();
        if matching.is_empty() {
            // An answer for args that have since changed.
            return Vec::new();
        }
        for name in matching {
            let asked = self.queries[&name].asked.clone().unwrap_or_default();
            let args = asked.split_once('\u{0}').map_or(String::new(), |(_, a)| a.to_string());
            match &result {
                Ok(v) => {
                    let state = &mut self.queries[&name];
                    state.in_flight = None;
                    state.ever_fetched = true;
                    state.result = Some((v.clone(), args, now_ms));
                    state.error = None;
                }
                Err(e) => {
                    let p = self.tool_problem(&name, e.clone(), Source::Query);
                    let state = &mut self.queries[&name];
                    state.in_flight = None;
                    state.ever_fetched = true;
                    state.error = Some(p);
                }
            }
            let refresh = self.refresh_ms(&name);
            let state = &mut self.queries[&name];
            state.next_refresh_ms = refresh.map(|r| now_ms + r);
        }
        let mut out = vec![Effect::Redraw];
        out.extend(self.run_queries(&HashSet::new()));
        out.extend(self.wake());
        out
    }

    fn tool_problem(&self, statement: &str, e: ToolError, source: Source) -> Problem {
        let tool = self
            .parsed
            .queries
            .iter()
            .find(|q| q.id == statement)
            .and_then(|q| q.tool.clone())
            .or_else(|| self.parsed.mutations.iter().find(|m| m.id == statement).and_then(|m| m.tool.clone()));
        let tool = match tool {
            Some(Node::Str(s)) => s,
            _ => String::new(),
        };
        let mut p = match e {
            ToolError::NotFound { tools } => {
                let mut p = Problem::new(source, "tool-not-found", format!("No data tool \"{tool}\""));
                p.hint = Some(format!("Tools: {}", tools.join(", ")));
                p
            }
            ToolError::Failed(m) => Problem::new(source, "tool-error", m),
        };
        p.statement_id = Some(statement.to_string());
        p.tool_name = Some(tool);
        p
    }

    fn refresh_ms(&self, name: &str) -> Option<u64> {
        let q = self.parsed.queries.iter().find(|q| q.id == name)?;
        let host = Page(self);
        let secs = js::to_number(&Eval::new(&self.lib, &host).eval(q.refresh.as_ref()?, false));
        (secs > 0.0).then(|| ((secs * 1000.0) as u64).max(self.min_refresh_ms))
    }

    fn wake(&self) -> Option<Effect> {
        self.queries.values().filter_map(|q| q.next_refresh_ms).min().map(|at_ms| Effect::Wake { at_ms })
    }

    /// Time passed: due refreshes fetch again.
    pub fn tick(&mut self, now_ms: u64) -> Vec<Effect> {
        self.now_ms = now_ms;
        let due: HashSet<String> = self
            .queries
            .iter()
            .filter(|(_, q)| q.next_refresh_ms.is_some_and(|t| t <= now_ms) && q.in_flight.is_none())
            .map(|(id, _)| id.clone())
            .collect();
        for id in &due {
            self.queries[id].next_refresh_ms = None;
        }
        let mut out = self.run_queries(&due);
        out.extend(self.wake());
        out
    }

    /// Fetches every query again (a Refresh button); a failed one retries.
    pub fn refresh(&mut self) -> Vec<Effect> {
        let all: HashSet<String> = self.queries.keys().cloned().collect();
        for q in self.queries.values_mut() {
            q.asked = None;
            q.error = None;
        }
        self.run_queries(&all)
    }

    /// Retries only queries that failed, leaving succeeded queries untouched.
    pub fn retry_failed(&mut self) -> Vec<Effect> {
        let failed: HashSet<String> =
            self.queries.iter().filter(|(_, q)| q.error.is_some()).map(|(id, _)| id.clone()).collect();
        if failed.is_empty() {
            return Vec::new();
        }
        for id in &failed {
            if let Some(q) = self.queries.get_mut(id) {
                q.asked = None;
                q.error = None;
            }
        }
        self.run_queries(&failed)
    }

    /// When a query's shown value was read: now-ish for a live one, earlier for a saved one;
    /// None while it shows its defaults.
    pub fn read_at(&self, statement: &str) -> Option<u64> {
        match self.queries.get(statement).and_then(|q| q.result.as_ref()) {
            Some((.., at)) => Some(*at),
            None => self.saved.get(statement).map(|s| s.at_ms),
        }
    }

    /// Writes a `$name` (a bound input, `@Set`).
    pub fn write(&mut self, name: &str, value: Value) -> Vec<Effect> {
        if !self.store.set(name, value, false) {
            return Vec::new();
        }
        let mut out = vec![Effect::Redraw];
        out.extend(self.run_queries(&HashSet::new()));
        out
    }

    /// Evaluates a reactive assignment transform (`$target = expr($value)`) with `$value` bound
    /// to `raw_value`, and writes the result to `target`.
    pub fn write_assign(&mut self, target: &str, expr: &Node, raw_value: Value) -> Vec<Effect> {
        let evaluated = {
            let host = PageWithExtra { runtime: self, extra: ("$value", &raw_value) };
            Eval::new(&self.lib, &host).eval(expr, false)
        };
        self.write(target, evaluated)
    }

    /// Writes through a binding value (`Value::Bind` or `Value::Assign`).
    pub fn write_binding(&mut self, binding: &Value, raw_value: Value) -> Vec<Effect> {
        match binding {
            Value::Bind(target) => self.write(target, raw_value),
            Value::Assign { target, expr } => self.write_assign(target, expr, raw_value),
            _ => Vec::new(),
        }
    }

    fn norm_form(form: Option<&str>) -> Option<&str> {
        form.filter(|f| !f.is_empty())
    }

    /// A form field's value (unwrapped), in form `form` or at page level.
    pub fn field(&self, form: Option<&str>, name: &str) -> Value {
        let raw = match Self::norm_form(form) {
            None => self.store.get(name),
            Some(f) => match self.store.get(f) {
                Some(Value::Map(m)) => m.get(name),
                _ => None,
            },
        };
        match raw {
            Some(Value::Map(m)) if m.contains_key("value") => m["value"].clone(),
            Some(v) => v.clone(),
            None => Value::Null,
        }
    }

    /// Sets a form field (`{value, componentType}`), in form `form` or at page level.
    pub fn set_field(&mut self, form: Option<&str>, component: &str, name: &str, value: Value) -> Vec<Effect> {
        let mut wrapped = Map::new();
        wrapped.insert("value".into(), value);
        wrapped.insert("componentType".into(), Value::Str(component.to_string()));
        let (key, v) = match Self::norm_form(form) {
            None => (name.to_string(), Value::Map(wrapped)),
            Some(f) => {
                let mut data = match self.store.get(f) {
                    Some(Value::Map(m)) => m.clone(),
                    _ => Map::new(),
                };
                data.insert(name.to_string(), Value::Map(wrapped));
                (f.to_string(), Value::Map(data))
            }
        };
        if self.store.set(&key, v, false) { vec![Effect::Redraw] } else { Vec::new() }
    }

    /// Hydrates a form field's default value only if it is not yet present in the store,
    /// preserving pristine status so untouched defaults do not count as user edits.
    /// Returns whether the store was updated.
    pub fn hydrate_default(&mut self, form: Option<&str>, component: &str, name: &str, value: Value) -> bool {
        let mut wrapped = Map::new();
        wrapped.insert("value".into(), value);
        wrapped.insert("componentType".into(), Value::Str(component.to_string()));
        match Self::norm_form(form) {
            None => {
                if self.store.get(name).is_some() {
                    return false;
                }
                self.store.set(name, Value::Map(wrapped), true)
            }
            Some(f) => {
                if let Some(Value::Map(m)) = self.store.get(f)
                    && m.contains_key(name)
                {
                    return false;
                }
                let pristine = self.store.get(f).is_none() || self.store.is_pristine(f);
                let mut data = match self.store.get(f) {
                    Some(Value::Map(m)) => m.clone(),
                    _ => Map::new(),
                };
                data.insert(name.to_string(), Value::Map(wrapped));
                self.store.set(f, Value::Map(data), pristine)
            }
        }
    }

    fn form_state(&self, form: Option<&str>) -> Value {
        if let Some(f) = Self::norm_form(form)
            && let Some(Value::Map(data)) = self.store.get(f)
        {
            let mut m = Map::new();
            m.insert(f.to_string(), Value::Map(data.clone()));
            return Value::Map(m);
        }
        Value::Map(self.store.snapshot())
    }

    /// A control was used: runs its plan, or with none sends `label` (spec §6.3).
    pub fn act(&mut self, label: &str, form: Option<&str>, action: Option<&Plan>) -> Vec<Effect> {
        let form = Self::norm_form(form);
        match action {
            Some(plan) => self.run_steps(plan.steps.clone(), form.map(str::to_string)),
            None => vec![Effect::Event(Event {
                kind: "continue_conversation".into(),
                params: Map::new(),
                message: label.to_string(),
                form_state: self.form_state(form),
                form_name: form.map(str::to_string),
            })],
        }
    }

    fn run_steps(&mut self, steps: Vec<Step>, form: Option<String>) -> Vec<Effect> {
        let mut out = Vec::new();
        let f = form.as_deref();
        let mut steps = steps.into_iter();
        while let Some(step) = steps.next() {
            match step {
                Step::Run { statement, mutation: true } => {
                    if matches!(self.mutations.get(&statement), Some(MutationStatus::Loading(_))) {
                        return out;
                    }
                    let Some(m) = self.parsed.mutations.iter().find(|m| m.id == statement).cloned() else {
                        return out;
                    };
                    let (tool, args) = {
                        let host = Page(self);
                        let ev = Eval::new(&self.lib, &host);
                        let tool = m.tool.as_ref().map_or(Value::Null, |t| ev.eval(t, false));
                        let args = m.args.as_ref().map_or(Value::Map(Map::new()), |a| ev.eval(a, false));
                        (js::to_string(&tool), args)
                    };
                    self.next_id += 1;
                    let id = self.next_id;
                    self.mutations.insert(statement.clone(), MutationStatus::Loading(id));
                    out.push(Effect::Fetch { id, statement, tool, args, mutation: true });
                    // The rest waits for it; a failure stops them.
                    self.waiting.insert(id, Waiting { rest: steps.collect(), form });
                    return out;
                }
                Step::Run { statement, mutation: false } => {
                    if let Some(q) = self.queries.get_mut(&statement) {
                        q.asked = None;
                    }
                    out.extend(self.run_queries(&HashSet::from([statement])));
                }
                Step::ToAssistant { message, context } => {
                    let mut params = Map::new();
                    if let Some(c) = context {
                        params.insert("context".into(), c);
                    }
                    out.push(Effect::Event(Event {
                        kind: "continue_conversation".into(),
                        params,
                        message,
                        form_state: self.form_state(f),
                        form_name: form.clone(),
                    }));
                }
                Step::OpenUrl { url } => {
                    let mut params = Map::new();
                    params.insert("url".into(), Value::Str(url));
                    out.push(Effect::Event(Event {
                        kind: "open_url".into(),
                        params,
                        message: String::new(),
                        form_state: self.form_state(f),
                        form_name: form.clone(),
                    }));
                }
                Step::Custom { name, params } => out.push(Effect::Event(Event {
                    kind: name,
                    params,
                    message: String::new(),
                    form_state: self.form_state(f),
                    form_name: form.clone(),
                })),
                Step::Set { target, value } => {
                    let v = {
                        let host = Page(self);
                        Eval::new(&self.lib, &host).eval(&value, false)
                    };
                    out.extend(self.write(&target, v));
                }
                Step::Reset { targets } => {
                    for t in targets {
                        let d = self.parsed.state.get(&t).cloned().unwrap_or(Value::Null);
                        if self.store.set(&t, d, true) {
                            out.push(Effect::Redraw);
                        }
                    }
                    out.extend(self.run_queries(&HashSet::new()));
                }
            }
        }
        out
    }

    /// The tree to draw, worked out with the current state and results.
    pub fn tree(&self) -> (Option<Arc<Element>>, Vec<Problem>) {
        let host = Page(self);
        let ev = Eval::new(&self.lib, &host);
        let tree = ev.root(&self.parsed);
        let problems = ev.problems.into_inner();
        (tree, problems)
    }

    /// Every problem: the parser's, the runtime's, and failed fetches.
    pub fn problems(&self) -> Vec<Problem> {
        self.tree_and_problems().1
    }

    /// The tree to draw and every problem, from one evaluation.
    pub fn tree_and_problems(&self) -> (Option<Arc<Element>>, Vec<Problem>) {
        let (tree, runtime) = self.tree();
        let mut out = self.parsed.errors.clone();
        out.extend(runtime);
        out.extend(self.queries.values().filter_map(|q| q.error.clone()));
        out.extend(self.mutations.values().filter_map(|m| match m {
            MutationStatus::Error(p) => Some(p.clone()),
            _ => None,
        }));
        (tree, out)
    }

    /// A query is fetching (or waiting on an upstream query), and whether it has failed.
    pub fn query_status(&self, statement: &str) -> (bool, bool) {
        self.queries.get(statement).map_or((false, false), |q| (q.in_flight.is_some() || q.waiting, q.error.is_some()))
    }

    /// True if any query is currently fetching or waiting on an upstream query.
    pub fn queries_loading(&self) -> bool {
        self.parsed.queries.iter().any(|q| self.query_status(&q.id).0)
    }

    /// True if `statement` is refetching after having already completed an earlier fetch.
    pub fn is_query_refetching(&self, statement: &str) -> bool {
        self.queries.get(statement).is_some_and(|q| q.in_flight.is_some() && q.ever_fetched)
    }

    fn query_value(&self, name: &str) -> Option<Value> {
        let state = self.queries.get(name)?;
        if let Some((v, ..)) = &state.result {
            return Some(v.clone());
        }
        // Saved earlier: the same args first, else any.
        if let Some(saved) = self.saved.get(name) {
            return Some(saved.value.clone());
        }
        let q = self.parsed.queries.iter().find(|q| q.id == name)?;
        let host = Page(self);
        Some(q.defaults.as_ref().map_or(Value::Null, |d| Eval::new(&self.lib, &host).eval(d, false)))
    }
}

/// The runtime as the evaluator's host.
struct Page<'a>(&'a Runtime);

impl Host for Page<'_> {
    fn state(&self, name: &str) -> Value {
        self.0.store.get(name).cloned().unwrap_or(Value::Null)
    }

    fn result(&self, name: &str) -> Value {
        if let Some(v) = self.0.query_value(name) {
            return v;
        }
        if let Some(status) = self.0.mutations.get(name) {
            let (s, data, error) = match status {
                MutationStatus::Idle => ("idle", Value::Null, Value::Null),
                MutationStatus::Loading(_) => ("loading", Value::Null, Value::Null),
                MutationStatus::Success(v) => ("success", v.clone(), Value::Null),
                MutationStatus::Error(p) => ("error", Value::Null, Value::Str(p.message.clone())),
            };
            let mut m = Map::new();
            m.insert("status".into(), Value::Str(s.into()));
            m.insert("data".into(), data);
            m.insert("error".into(), error);
            return Value::Map(m);
        }
        Value::Null
    }

    fn function(&self, name: &str, args: &Map) -> Result<Value, String> {
        match self.0.functions.get(name) {
            Some(f) => f(args),
            None => Err(format!("no implementation of @{name}")),
        }
    }
}

/// Overlay host that binds one extra `$state` variable (such as `$value` for reactive transforms).
struct PageWithExtra<'a> {
    runtime: &'a Runtime,
    extra: (&'a str, &'a Value),
}

impl Host for PageWithExtra<'_> {
    fn state(&self, name: &str) -> Value {
        if name == self.extra.0 {
            return self.extra.1.clone();
        }
        Page(self.runtime).state(name)
    }

    fn result(&self, name: &str) -> Value {
        Page(self.runtime).result(name)
    }

    fn function(&self, name: &str, args: &Map) -> Result<Value, String> {
        Page(self.runtime).function(name, args)
    }
}

fn canonical_json(v: &Value) -> String {
    let mut out = String::new();
    write_canonical_json(v, &mut out);
    out
}

fn write_canonical_json(v: &Value, out: &mut String) {
    match v {
        Value::Null | Value::Expr(_) | Value::Pending => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Num(n) if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 => {
            out.push_str(&(*n as i64).to_string());
        }
        Value::Num(n) => match serde_json::Number::from_f64(*n) {
            Some(num) => out.push_str(&num.to_string()),
            None => out.push_str("null"),
        },
        Value::Str(s) => out.push_str(&serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())),
        Value::List(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical_json(item, out);
            }
            out.push(']');
        }
        Value::Map(fields) => {
            let mut keys: Vec<&String> = fields.keys().collect();
            keys.sort_unstable();
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).unwrap_or_else(|_| "\"\"".into()));
                out.push(':');
                write_canonical_json(&fields[k], out);
            }
            out.push('}');
        }
        other => out.push_str(&other.to_json().to_string()),
    }
}
