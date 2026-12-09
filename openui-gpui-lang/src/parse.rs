//! A program (spec §2): statements classified, the entry picked, references resolved, and what
//! the page needs to run: state defaults, queries, mutations.

use std::collections::HashSet;
use std::sync::Arc;

use indexmap::IndexMap;

use crate::eval::{Eval, Host};
use crate::lex::tokenize;
use crate::library::{Kind, Library, is_builtin, is_reserved};
use crate::materialize::{At, Ctx};
use crate::problem::Problem;
use crate::schema::{Issue, NoRoot};
use crate::source::{auto_close, prepare};
use crate::syntax::{Raw, expression, split};
use crate::value::{Element, Map, Node, Value};

/// A statement, classified (spec §2.1).
#[derive(Clone, Debug, PartialEq)]
pub enum Statement {
    Value { id: String, expr: Node },
    State { id: String, init: Node },
    Query { id: String, args: Vec<Node>, expr: Node },
    Mutation { id: String, args: Vec<Node>, expr: Node },
}

impl Statement {
    pub fn id(&self) -> &str {
        match self {
            Statement::Value { id, .. }
            | Statement::State { id, .. }
            | Statement::Query { id, .. }
            | Statement::Mutation { id, .. } => id,
        }
    }

    pub fn expr(&self) -> &Node {
        match self {
            Statement::Value { expr, .. } | Statement::Query { expr, .. } | Statement::Mutation { expr, .. } => expr,
            Statement::State { init, .. } => init,
        }
    }

    pub fn classify(raw: &Raw, expr: Node) -> Statement {
        let id = raw.id.clone();
        if let Node::Call(c) = &expr
            && is_reserved(&c.name)
        {
            let args = c.args.clone();
            return if c.name == "Query" {
                Statement::Query { id, args, expr }
            } else {
                Statement::Mutation { id, args, expr }
            };
        }
        if raw.state { Statement::State { id, init: expr } } else { Statement::Value { id, expr } }
    }
}

/// A query: `name = Query(tool, args, defaults, refreshSeconds?)`, lowered.
#[derive(Clone, Debug, PartialEq)]
pub struct QueryInfo {
    pub id: String,
    pub tool: Option<Node>,
    pub args: Option<Node>,
    pub defaults: Option<Node>,
    pub refresh: Option<Node>,
    /// The `$names` its args read.
    pub deps: Vec<String>,
    /// The queries whose results its tool or args read.
    pub waits_for: Vec<String>,
}

/// A mutation, lowered.
#[derive(Clone, Debug, PartialEq)]
pub struct MutationInfo {
    pub id: String,
    pub tool: Option<Node>,
    pub args: Option<Node>,
}

/// A parsed program.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Parsed {
    pub root: Option<Arc<Element>>,
    /// An entry only the runtime can pick (`root = $t ? A : B`).
    pub root_expr: Option<Node>,
    /// The text ended inside a string or a bracket.
    pub incomplete: bool,
    pub unresolved: Vec<String>,
    pub orphans: Vec<String>,
    pub count: usize,
    pub errors: Vec<Problem>,
    /// `$name` → default.
    pub state: Map,
    pub queries: Vec<QueryInfo>,
    pub mutations: Vec<MutationInfo>,
    /// Queries in a cycle (spec §6.1): they never run.
    pub cycles: Vec<String>,
    /// The statements as parsed, by name. Shared: a stream hands the same completed statements
    /// to every parse.
    pub statements: IndexMap<String, Arc<Statement>>,
}

fn empty(incomplete: bool) -> Parsed {
    Parsed { incomplete, ..Parsed::default() }
}

/// Statements in `text` (already prepared), each parsed.
pub fn statements(text: &str) -> Vec<Statement> {
    split(&tokenize(text))
        .into_iter()
        .map(|raw| {
            let expr = expression(&raw.tokens);
            Statement::classify(&raw, expr)
        })
        .collect()
}

/// Insert keeping the first position of a name: the later definition wins, where the first was.
pub fn insert(map: &mut IndexMap<String, Arc<Statement>>, s: Statement) {
    map.insert(s.id().to_string(), Arc::new(s));
}

/// A whole text at once.
pub fn parse(input: &str, lib: &Library) -> Parsed {
    let prepared = prepare(input);
    if prepared.is_empty() {
        return empty(true);
    }
    let (text, incomplete) = auto_close(&prepared);
    let list = statements(&text);
    if list.is_empty() {
        return empty(incomplete);
    }
    // Auto-closing only closes the last statement.
    let open = list.last().filter(|_| incomplete).map(|s| s.id().to_string());
    let mut map = IndexMap::new();
    for s in list {
        insert(&mut map, s);
    }
    let count = map.len();
    build(map, incomplete, open.as_deref(), false, count, lib, None)
}

/// A `$name` at the very end of streamed text that may still grow, and the statements it is in.
pub struct PartialRef {
    pub name: String,
    pub statements: HashSet<String>,
}

fn state_refs(node: &Node) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    node.walk(&mut |n| {
        if let Node::State(s) = n
            && !out.contains(s)
        {
            out.push(s.clone());
        }
    });
    out
}

fn query_reads(nodes: &[&Option<Node>]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for n in nodes.iter().copied().flatten() {
        n.walk(&mut |n| {
            if let Node::Result { name, mutation: false } = n
                && !out.contains(name)
            {
                out.push(name.clone());
            }
        });
    }
    out
}

/// Loops of queries that read each other's results, members in statement order.
fn query_cycles(queries: &[QueryInfo]) -> Vec<Vec<String>> {
    let order: IndexMap<&str, usize> = queries.iter().enumerate().map(|(i, q)| (q.id.as_str(), i)).collect();
    let mut done: HashSet<String> = HashSet::new();
    let mut path: Vec<String> = Vec::new();
    let mut cycles = Vec::new();
    fn visit(
        id: &str,
        queries: &[QueryInfo],
        order: &IndexMap<&str, usize>,
        done: &mut HashSet<String>,
        path: &mut Vec<String>,
        cycles: &mut Vec<Vec<String>>,
    ) {
        path.push(id.to_string());
        let reads = order.get(id).map(|&i| queries[i].waits_for.clone()).unwrap_or_default();
        for dep in reads {
            if let Some(at) = path.iter().position(|p| *p == dep) {
                let mut cycle = path[at..].to_vec();
                cycle.sort_by_key(|c| order.get(c.as_str()).copied().unwrap_or(usize::MAX));
                cycles.push(cycle);
            } else if order.contains_key(dep.as_str()) && !done.contains(&dep) {
                visit(&dep, queries, order, done, path, cycles);
            }
        }
        path.pop();
        done.insert(id.to_string());
    }
    for q in queries {
        if !done.contains(&q.id) {
            visit(&q.id, queries, &order, &mut done, &mut path, &mut cycles);
        }
    }
    cycles
}

/// Reads defaults declared so far; query results are null.
struct Defaults<'a>(&'a Map);

impl Host for Defaults<'_> {
    fn state(&self, name: &str) -> Value {
        self.0.get(name).cloned().unwrap_or(Value::Null)
    }
    fn result(&self, _: &str) -> Value {
        Value::Null
    }
}

/// A state default (spec §5.1): worked out once, with the built-ins and the defaults above it.
fn state_default(value: Value, declared: &Map, lib: &Library) -> Value {
    match value {
        Value::Expr(node) => {
            let mut only_builtins = true;
            node.walk(&mut |n| {
                if let Node::Call(c) = n
                    && !lib.call(&c.name).is_some_and(|d| d.builtin && d.kind == Kind::Function)
                {
                    only_builtins = false;
                }
            });
            if !only_builtins {
                return Value::Null;
            }
            let host = Defaults(declared);
            Eval::new(lib, &host).eval(&node, false)
        }
        Value::List(items) => Value::List(items.into_iter().map(|i| state_default(i, declared, lib)).collect()),
        Value::Map(m) => Value::Map(m.into_iter().map(|(k, v)| (k, state_default(v, declared, lib))).collect()),
        v => v,
    }
}

/// A call to a library component: not a function, built-in, Query or Mutation.
fn component_call(node: Option<&Node>) -> Option<&str> {
    match node {
        Some(Node::Call(c)) if !c.func && !is_builtin(&c.name) && !is_reserved(&c.name) => Some(&c.name),
        _ => None,
    }
}

/// Builds the result from the statements (spec §2.2–2.4). `incomplete`: the text needed
/// closing; `open`: the statement in `map` that did, whose elements are partial; `streaming`: more text may arrive, so references to statements not written yet are
/// [`Value::Pending`].
pub fn build(
    map: IndexMap<String, Arc<Statement>>,
    incomplete: bool,
    open: Option<&str>,
    streaming: bool,
    count: usize,
    lib: &Library,
    partial_ref: Option<&PartialRef>,
) -> Parsed {
    let entry: Option<(String, bool)> = if map.contains_key("root") {
        Some(("root".into(), false))
    } else {
        map.values()
            .find(|s| {
                matches!(&***s, Statement::Value { expr, .. } if component_call(Some(expr)).is_some_and(|n| Some(n) == lib.root.as_deref()))
            })
            .map(|s| (s.id().to_string(), true))
    };
    let syms: IndexMap<&str, &Node> = map.iter().map(|(id, s)| (id.as_str(), s.expr())).collect();
    let mut ctx = Ctx::new(&syms, lib, false, open);
    // Lowered below without a reference: the entry, and state, queries and mutations.
    let direct = map.iter().filter(|(_, s)| !matches!(&***s, Statement::Value { .. })).map(|(id, _)| id.as_str());
    ctx.roots(entry.iter().map(|e| e.0.as_str()).chain(direct));
    for (id, s) in &map {
        if Some(id) == entry.as_ref().map(|e| &e.0) || !matches!(&**s, Statement::Value { .. }) {
            continue;
        }
        ctx.unreached.insert(id.clone());
    }
    ctx.report.current = entry.as_ref().map(|e| e.0.clone());
    let mut root = None;
    let mut root_expr = None;
    if let Some((id, _)) = &entry {
        match ctx.within(id, |ctx| ctx.value(syms[id.as_str()], streaming)) {
            Value::Element(mut el) => {
                Arc::make_mut(&mut el).statement = Some(id.clone());
                root = Some(el);
            }
            Value::Expr(node) => {
                let mut has_component = false;
                node.walk(&mut |n| has_component |= component_call(Some(n)).is_some());
                if has_component {
                    root_expr = Some(*node);
                }
            }
            _ => {}
        }
    }

    // State, queries and mutations.
    let mut state = Map::new();
    let mut queries = Vec::new();
    let mut mutations = Vec::new();
    for s in map.values() {
        match &**s {
            Statement::State { id, init } => {
                // As the reference does: problems here name the entry's statement.
                let prev = ctx.report.partial;
                ctx.report.partial = open == Some(id.as_str());
                let lowered = ctx.value(init, false);
                ctx.report.partial = prev;
                let v = state_default(lowered, &state, lib);
                state.insert(id.clone(), v);
            }
            Statement::Query { id, args, .. } => {
                let a: Vec<Node> =
                    ctx.within(id, |ctx| args.iter().map(|a| ctx.expr(a, &HashSet::new(), At::Plain)).collect());
                let get = |i: usize| a.get(i).cloned();
                let deps = get(1).map(|n| state_refs(&n)).unwrap_or_default();
                let waits_for = query_reads(&[&get(0), &get(1)]);
                queries.push(QueryInfo {
                    id: id.clone(),
                    tool: get(0),
                    args: get(1),
                    defaults: get(2),
                    refresh: get(3),
                    deps,
                    waits_for,
                });
            }
            Statement::Mutation { id, args, .. } => {
                let a: Vec<Node> =
                    ctx.within(id, |ctx| args.iter().map(|a| ctx.expr(a, &HashSet::new(), At::Plain)).collect());
                mutations.push(MutationInfo { id: id.clone(), tool: a.first().cloned(), args: a.get(1).cloned() });
            }
            Statement::Value { .. } => {}
        }
    }
    let mut cycles: Vec<String> = Vec::new();
    for cycle in query_cycles(&queries) {
        cycles.extend(cycle.iter().filter(|c| !cycles.contains(c)).cloned().collect::<Vec<_>>());
        let first = cycle[0].clone();
        ctx.within(&first, |ctx| ctx.report.push("Query", "", Issue::QueryCycle { cycle }));
    }
    // A `$name` used and not declared is declared with null.
    for s in map.values() {
        let nodes: Vec<&Node> = match &**s {
            Statement::State { init, .. } => vec![init],
            Statement::Value { expr, .. } => vec![expr],
            Statement::Query { args, .. } | Statement::Mutation { args, .. } => args.iter().collect(),
        };
        for node in nodes {
            for dep in state_refs(node) {
                if partial_ref.is_some_and(|p| p.name == dep && p.statements.contains(s.id())) {
                    continue;
                }
                state.entry(dep).or_insert(Value::Null);
            }
        }
    }

    ctx.report.current = entry.as_ref().map(|e| e.0.clone());
    let root_name = lib.root.clone().unwrap_or_default();
    match &entry {
        None => ctx.report.push(&root_name, "", Issue::NoRoot { reason: NoRoot::Missing }),
        Some((id, fallback)) => {
            let resolves = {
                let mut node = syms.get(id.as_str()).copied();
                let mut seen = HashSet::new();
                while let Some(Node::Ref(n)) = node {
                    if !seen.insert(n.clone()) {
                        break;
                    }
                    node = syms.get(n.as_str()).copied();
                }
                component_call(node).is_some()
            };
            if root.is_none() && root_expr.is_none() && !resolves {
                ctx.report.push(&root_name, "", Issue::NoRoot { reason: NoRoot::NotComponent });
            } else if *fallback {
                let reason = if root.is_some() { NoRoot::Fallback } else { NoRoot::Missing };
                ctx.report.push(&root_name, "", Issue::NoRoot { reason });
            }
        }
    }
    let orphans = if entry.is_some() { ctx.unreached.iter().cloned().collect() } else { Vec::new() };
    Parsed {
        root,
        root_expr,
        incomplete,
        unresolved: ctx.unresolved,
        orphans,
        count,
        errors: ctx.report.errors,
        state,
        queries,
        mutations,
        cycles,
        statements: map,
    }
}
