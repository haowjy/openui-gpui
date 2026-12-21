//! A running page (spec §5, §6): the state store, forms, actions and queries. Synchronous and
//! UI-free: every call returns the [`Effect`]s the host carries out (fetch a tool, wake later,
//! hand an event to the app, redraw), and the host answers fetches with [`Runtime::deliver`].

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use indexmap::IndexMap;

use crate::eval::{Eval, Host};
use crate::js;
use crate::library::Library;
use crate::message::KeptState;
use crate::parse::Parsed;
use crate::problem::{Problem, Source};
use crate::value::{Binding, Element, Map, Node, Plan, Step, Value};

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
    /// On the clock the host passes to [`Runtime::deliver`]. It is stored with the page, so
    /// use one that means the same later (`OpenUiView` passes Unix milliseconds).
    pub at_ms: u64,
    /// Shared with the runtime's cache, so keeping the page (on every state change) copies no
    /// result.
    pub value: Arc<Value>,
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

/// A query statement: which fetch it shows. Its data, loading and failure live in the cache
/// entry under `key`, so queries asking the same thing share one fetch and one answer.
#[derive(Clone, Debug, Default)]
struct QueryState {
    /// Tool and canonical args of what it asks now.
    key: Option<String>,
    /// What it asked before; shown while `key` has no answer yet.
    prev_key: Option<String>,
    next_refresh_ms: Option<u64>,
}

/// One fetch by key (tool + canonical args).
#[derive(Clone, Debug)]
struct Entry {
    args: Value,
    data: Option<Arc<Value>>,
    /// When `data` came.
    at_ms: u64,
    in_flight: Option<u64>,
    /// Live data that must not leave the runtime as a saved read.
    private: bool,
    /// The last fetch failed (without the statement: every query on the key shares it).
    error: Option<Problem>,
}

struct RestoredRead {
    read: SavedRead,
    private: bool,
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
    tool: String,
    rest: Vec<Step>,
    form: Option<String>,
}

pub struct Runtime {
    lib: Arc<Library>,
    parsed: Parsed,
    store: Store,
    queries: IndexMap<String, QueryState>,
    cache: HashMap<String, Entry>,
    mutations: IndexMap<String, MutationStatus>,
    saved: IndexMap<String, RestoredRead>,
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
            cache: HashMap::new(),
            mutations: IndexMap::new(),
            saved: IndexMap::new(),
            reply: Reply::Streaming,
            next_id: 0,
            waiting: HashMap::new(),
            min_refresh_ms: 0,
            now_ms: 0,
        }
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

    /// Restores what a stored page kept: state the person set, and saved query results. A query
    /// whose args read the restored state asks again.
    pub fn restore(&mut self, kept: KeptState) -> Vec<Effect> {
        self.install_kept(kept);
        let mut out = vec![Effect::Redraw];
        out.extend(self.run_queries(&HashSet::new()));
        out
    }

    fn install_kept(&mut self, kept: KeptState) {
        self.store.initialize(&Map::new(), &kept.state);
        self.saved = kept.saved.into_iter().map(|(id, read)| (id, RestoredRead { read, private: false })).collect();
    }

    /// Query results read this time (or saved before), to keep with the page.
    pub fn saved(&self) -> IndexMap<String, SavedRead> {
        let mut out: IndexMap<_, _> = self
            .saved
            .iter()
            .filter(|(_, saved)| !saved.private)
            .map(|(id, saved)| (id.clone(), saved.read.clone()))
            .collect();
        for id in self.queries.keys() {
            if let Some(e) = self.shown(id) {
                if e.private {
                    out.shift_remove(id);
                } else if let Some(value) = &e.data {
                    out.insert(id.clone(), SavedRead { args: e.args.clone(), at_ms: e.at_ms, value: value.clone() });
                }
            }
        }
        out
    }

    /// Keeps queries that read private state out of [`Self::saved`], without changing
    /// their live values. Mark the cache entries, not just the statement: other queries
    /// can show the same entry, and a query can keep showing it while asking for new args.
    pub fn protect_reads(&mut self, private_state: impl Fn(&str) -> bool) {
        let mut private = HashSet::new();
        loop {
            let before = private.len();
            for q in &self.parsed.queries {
                if private.contains(q.id.as_str()) {
                    continue;
                }
                let mut reads_private = q.deps.iter().any(|name| private_state(name));
                if let Some(tool) = &q.tool {
                    tool.walk(&mut |node| {
                        reads_private |= matches!(node, Node::State(name) if private_state(name));
                    });
                }
                if !reads_private
                    && !q
                        .waits_for
                        .iter()
                        .any(|id| private.contains(id.as_str()) || self.shown(id).is_some_and(|e| e.private))
                {
                    continue;
                }
                private.insert(q.id.as_str());
                if let Some(saved) = self.saved.get_mut(&q.id) {
                    saved.private = true;
                }
                let state = &self.queries[&q.id];
                for key in [&state.key, &state.prev_key].into_iter().flatten() {
                    if let Some(entry) = self.cache.get_mut(key) {
                        entry.private = true;
                    }
                }
            }
            if before == private.len() {
                break;
            }
        }
    }

    /// A new parse of the program, and where its reply stands. For [`Reply::Ended`], pass a
    /// complete parse (no pending values); for [`Reply::Stopped`], the last streaming parse, so
    /// the page keeps what arrived (its pending values draw as nothing). Only an ended reply
    /// runs queries.
    pub fn set_program(&mut self, parsed: Parsed, reply: Reply) -> Vec<Effect> {
        self.set_program_with_kept(parsed, reply, None)
    }

    /// Installs a stored program and its context together, then runs the new program's queries.
    pub fn set_program_with_kept(&mut self, parsed: Parsed, reply: Reply, kept: Option<KeptState>) -> Vec<Effect> {
        if let Some(kept) = kept {
            self.install_kept(kept);
        }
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

    /// Fetches what each query asks that has no answer yet, and again for the queries `force`
    /// names. A query reading another's result waits until that one has data.
    fn run_queries(&mut self, force: &HashSet<String>) -> Vec<Effect> {
        if self.reply != Reply::Ended {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut done = HashSet::new();
        let first_id = self.next_id;
        for i in 0..self.parsed.queries.len() {
            self.run_query(i, force, first_id, &mut done, &mut out);
        }
        // Drop answers no query shows any more.
        let queries = &self.queries;
        self.cache
            .retain(|k, _| queries.values().any(|q| q.key.as_deref() == Some(k) || q.prev_key.as_deref() == Some(k)));
        out
    }

    /// Runs the queries this one reads first, so a cached answer they find this pass unblocks it
    /// whatever order the statements come in.
    fn run_query(
        &mut self,
        index: usize,
        force: &HashSet<String>,
        first_id: u64,
        done: &mut HashSet<usize>,
        out: &mut Vec<Effect>,
    ) {
        if !done.insert(index) {
            return;
        }
        let q = &self.parsed.queries[index];
        let (id, waits_for) = (q.id.clone(), q.waits_for.clone());
        if self.parsed.cycles.contains(&id) {
            return;
        }
        for dep in &waits_for {
            if let Some(i) = self.parsed.queries.iter().position(|q| q.id == *dep) {
                self.run_query(i, force, first_id, done, out);
            }
        }
        if waits_for.iter().any(|w| self.shown(w).is_none()) {
            return;
        }
        let (tool, args) = {
            let q = &self.parsed.queries[index];
            let host = Page(self);
            let ev = Eval::new(&self.lib, &host);
            let tool = q.tool.as_ref().map_or(Value::Null, |t| ev.eval(t, false));
            let args = q.args.as_ref().map_or(Value::Map(Map::new()), |a| ev.eval(a, false));
            (tool, args)
        };
        let tool = match tool {
            Value::Str(s) => s,
            Value::Null => return,
            v => js::to_string(&v),
        };
        let key = format!("{tool}\u{0}{}", sorted_keys(args.to_json()));
        let refresh = self.refresh_ms(&id);
        let state = self.queries.entry(id.clone()).or_default();
        if state.key.as_deref() != Some(key.as_str()) {
            state.prev_key = state.key.replace(key.clone());
        }
        let entry = self.cache.entry(key).or_insert_with(|| Entry {
            args: args.clone(),
            data: None,
            at_ms: 0,
            in_flight: None,
            private: false,
            error: None,
        });
        let settled = entry.data.is_some() || entry.error.is_some();
        // Started already this pass (another query asking the same, or this one forced twice).
        let fresh = entry.in_flight.is_some_and(|i| i > first_id);
        if !fresh && (force.contains(&id) || (!settled && entry.in_flight.is_none())) {
            self.next_id += 1;
            entry.in_flight = Some(self.next_id);
            entry.error = None;
            state.next_refresh_ms = None;
            out.push(Effect::Fetch { id: self.next_id, statement: id, tool, args, mutation: false });
        } else if entry.in_flight.is_none() && state.next_refresh_ms.is_none() {
            state.next_refresh_ms = refresh.and_then(|r| self.now_ms.checked_add(r));
        }
    }

    /// A fetch came back.
    pub fn deliver(&mut self, id: u64, result: Result<Value, ToolError>, now_ms: u64) -> Vec<Effect> {
        self.now_ms = now_ms;
        if let Some((name, _)) =
            self.mutations.iter().find(|(_, s)| matches!(s, MutationStatus::Loading(i) if *i == id))
        {
            let name = name.clone();
            let w = self.waiting.remove(&id);
            let ok = result.is_ok();
            let status = match result {
                Ok(v) => MutationStatus::Success(v),
                Err(e) => {
                    let tool = w.as_ref().map_or("", |w| &w.tool);
                    MutationStatus::Error(tool_problem(Some(&name), tool, e, Source::Mutation))
                }
            };
            self.mutations.insert(name, status);
            let mut out = vec![Effect::Redraw];
            if let Some(w) = w
                && ok
            {
                out.extend(self.run_steps(w.rest, w.form));
            }
            return out;
        }
        let Some((key, entry)) = self.cache.iter_mut().find(|(_, e)| e.in_flight == Some(id)) else {
            // Superseded by a later fetch of the same thing.
            return Vec::new();
        };
        entry.in_flight = None;
        let key = key.clone();
        if !self.queries.values().any(|q| q.key.as_deref() == Some(key.as_str())) {
            // An answer for args that have since changed.
            return Vec::new();
        }
        match result {
            Ok(v) => {
                entry.data = Some(Arc::new(v));
                entry.at_ms = now_ms;
                for q in self.queries.values_mut().filter(|q| q.key.as_deref() == Some(key.as_str())) {
                    q.prev_key = None;
                }
            }
            Err(e) => {
                let tool = key.split_once('\u{0}').map_or("", |(t, _)| t);
                entry.error = Some(tool_problem(None, tool, e, Source::Query));
            }
        }
        let mut out = vec![Effect::Redraw];
        out.extend(self.run_queries(&HashSet::new()));
        out.extend(self.wake());
        out
    }

    fn refresh_ms(&self, name: &str) -> Option<u64> {
        let q = self.parsed.queries.iter().find(|q| q.id == name)?;
        let host = Page(self);
        let secs = js::to_number(&Eval::new(&self.lib, &host).eval(q.refresh.as_ref()?, false));
        (secs > 0.0).then(|| ((secs * 1000.0) as u64).max(self.min_refresh_ms))
    }

    fn wake(&self) -> Option<Effect> {
        if self.reply != Reply::Ended {
            return None;
        }
        // A shared fetch can leave another reader's deadline due. Its delivery will re-arm
        // the timer; waking before then would repeatedly tick at the same past deadline.
        self.queries
            .iter()
            .filter(|(id, _)| !self.in_flight(id))
            .filter_map(|(_, q)| q.next_refresh_ms)
            .min()
            .map(|at_ms| Effect::Wake { at_ms })
    }

    /// Time passed: due refreshes fetch again.
    pub fn tick(&mut self, now_ms: u64) -> Vec<Effect> {
        self.now_ms = now_ms;
        let due: HashSet<String> = self
            .queries
            .iter()
            .filter(|(id, q)| q.next_refresh_ms.is_some_and(|t| t <= now_ms) && !self.in_flight(id))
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
        self.run_queries(&all)
    }

    /// Retries only queries that failed, leaving succeeded queries untouched.
    pub fn retry_failed(&mut self) -> Vec<Effect> {
        let failed: HashSet<String> =
            self.queries.keys().filter(|id| self.entry(id).is_some_and(|e| e.error.is_some())).cloned().collect();
        if failed.is_empty() {
            return Vec::new();
        }
        self.run_queries(&failed)
    }

    /// When a query's shown value was read: now-ish for a live one, earlier for a saved one;
    /// None while it shows its defaults.
    pub fn read_at(&self, statement: &str) -> Option<u64> {
        match self.shown(statement) {
            Some(e) => Some(e.at_ms),
            None => self.saved.get(statement).map(|s| s.read.at_ms),
        }
    }

    /// The cache entry of what a query asks now.
    fn entry(&self, statement: &str) -> Option<&Entry> {
        self.cache.get(self.queries.get(statement)?.key.as_ref()?)
    }

    /// The entry whose answer a query shows: what it asks now, or while that has none, what it
    /// asked before.
    fn shown(&self, statement: &str) -> Option<&Entry> {
        let q = self.queries.get(statement)?;
        [&q.key, &q.prev_key].into_iter().flatten().filter_map(|k| self.cache.get(k)).find(|e| e.data.is_some())
    }

    fn in_flight(&self, statement: &str) -> bool {
        self.entry(statement).is_some_and(|e| e.in_flight.is_some())
    }

    /// Fetching, or waiting on a query that is: derived on every read, so a query whose input
    /// will never come (a `null` tool, a failure) doesn't leave its readers loading.
    fn pending(&self, statement: &str, seen: &mut HashSet<String>) -> bool {
        if !seen.insert(statement.to_string()) {
            return false;
        }
        if self.in_flight(statement) {
            return true;
        }
        let Some(q) = self.parsed.queries.iter().find(|q| q.id == statement) else { return false };
        q.waits_for.iter().any(|w| self.shown(w).is_none()) && q.waits_for.iter().any(|w| self.pending(w, seen))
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

    /// Writes what a control bound to `binding` reports: as is, or through its transform with
    /// `$value` as `value` (`$target = expr($value)`).
    pub fn write_binding(&mut self, binding: &Binding, value: Value) -> Vec<Effect> {
        let value = match &binding.transform {
            None => value,
            Some(expr) => {
                let host = PageWithExtra { runtime: self, extra: ("$value", &value) };
                Eval::new(&self.lib, &host).eval(expr, false)
            }
        };
        self.write(&binding.target, value)
    }

    /// A form field's value (unwrapped), in form `form` or at page level.
    pub fn field(&self, form: Option<&str>, name: &str) -> Value {
        let raw = match form {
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
        let (key, v) = match form {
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
        match form {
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
        if let Some(f) = form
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
                    let tool_name = tool.clone();
                    out.push(Effect::Fetch { id, statement, tool, args, mutation: true });
                    // The rest waits for it; a failure stops them.
                    self.waiting.insert(id, Waiting { tool: tool_name, rest: steps.collect(), form });
                    return out;
                }
                Step::Run { statement, mutation: false } => {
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

    /// The tree to draw, worked out with the current state and results, and every problem: the
    /// parser's, the evaluation's, and failed fetches and mutations.
    pub fn tree(&self) -> (Option<Arc<Element>>, Vec<Problem>) {
        let host = Page(self);
        let ev = Eval::new(&self.lib, &host);
        let tree = ev.root(&self.parsed);
        let mut out = self.parsed.errors.clone();
        out.extend(ev.problems.into_inner());
        out.extend(self.queries.keys().filter_map(|id| {
            let mut p = self.entry(id)?.error.clone()?;
            p.statement_id = Some(id.clone());
            Some(p)
        }));
        out.extend(self.mutations.values().filter_map(|m| match m {
            MutationStatus::Error(p) => Some(p.clone()),
            _ => None,
        }));
        (tree, out)
    }

    /// Every problem [`tree`](Self::tree) reports.
    pub fn problems(&self) -> Vec<Problem> {
        self.tree().1
    }

    /// A query is fetching (or waiting on one that is), and whether its last fetch failed.
    pub fn query_status(&self, statement: &str) -> (bool, bool) {
        (self.pending(statement, &mut HashSet::new()), self.entry(statement).is_some_and(|e| e.error.is_some()))
    }

    /// True while any query is fetching.
    pub fn queries_loading(&self) -> bool {
        self.queries.keys().any(|id| self.in_flight(id))
    }

    fn query_value(&self, name: &str) -> Option<Value> {
        self.queries.get(name)?;
        if let Some(e) = self.shown(name) {
            return e.data.as_deref().cloned();
        }
        // Saved earlier, whatever it asked then: shown until a live answer comes.
        if let Some(saved) = self.saved.get(name) {
            return Some((*saved.read.value).clone());
        }
        let q = self.parsed.queries.iter().find(|q| q.id == name)?;
        let host = Page(self);
        Some(q.defaults.as_ref().map_or(Value::Null, |d| Eval::new(&self.lib, &host).eval(d, false)))
    }
}

/// A failed fetch as a problem; a query's statement is filled in when it is reported.
fn tool_problem(statement: Option<&str>, tool: &str, e: ToolError, source: Source) -> Problem {
    let mut p = match e {
        ToolError::NotFound { tools } => {
            let mut p = Problem::new(source, "tool-not-found", format!("No data tool \"{tool}\""));
            p.hint = Some(format!("Tools: {}", tools.join(", ")));
            p
        }
        ToolError::Failed(m) => Problem::new(source, "tool-error", m),
    };
    p.statement_id = statement.map(str::to_string);
    p.tool_name = Some(tool.to_string());
    p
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
        match self.0.lib.call(name).and_then(|c| c.run.as_ref()) {
            Some(run) => run(args),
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

/// JSON with every object's keys sorted, so equal args give one cache key.
fn sorted_keys(json: serde_json::Value) -> serde_json::Value {
    use serde_json::Value as J;
    match json {
        J::Object(fields) => {
            let mut fields: Vec<_> = fields.into_iter().collect();
            fields.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            J::Object(fields.into_iter().map(|(k, v)| (k, sorted_keys(v))).collect())
        }
        J::Array(items) => J::Array(items.into_iter().map(sorted_keys).collect()),
        other => other,
    }
}
