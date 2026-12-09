//! Lowering a statement's syntax against the library, in one pass: references resolved (and
//! cycles found), component args named and checked, literals turned into values, and what only
//! the runtime can work out kept as expressions.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};

use crate::js;
use crate::library::{Kind, Library, is_reserved};
use crate::schema::{Checked, Issue, Report, Resolved, check, resolve_invalid, signature};
use crate::value::{Call, Element, Map, Node, Plan, Step, Value};

/// How deep a lowered value may nest, references followed.
pub const MAX_DEPTH: usize = 200;
/// How many nodes one program may lower to, references followed (each use counts).
pub const MAX_SIZE: usize = 200_000;

#[derive(Clone)]
enum Lowered {
    Value(Value),
    Node(Node),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Mode {
    Expr(At),
    Plain,
    Render,
}

/// Where an expression sits, for the pending rules: a component's props and list items get them
/// however the component is produced (an expression builds components in `Eval::call`).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum At {
    /// Plain computation, or a finished reply: no pending values.
    Plain,
    /// In a streaming reply's tree, not itself a prop: a component built here gets slots.
    Render,
    /// A component's prop, or an item of a list (or value of an object) that is one.
    Slot,
}

impl At {
    /// Where a component's args sit, built at `self`.
    fn args(self) -> At {
        if self == At::Plain { At::Plain } else { At::Slot }
    }

    /// Where an operand of computation sits: what it computes is not a slot, but a component
    /// built inside it (`$show && Card(…)`) still has slots.
    fn operand(self) -> At {
        if self == At::Plain { At::Plain } else { At::Render }
    }
}

pub struct Ctx<'a> {
    /// The statements' expressions, by name.
    pub syms: &'a IndexMap<&'a str, &'a Node>,
    pub lib: &'a Library,
    pub report: Report,
    /// The statement whose text needed closing: only it (and values lowered from it) are partial.
    open: Option<&'a str>,
    /// Bumped whenever lowering enters `open` (or reads a memoized value that did).
    open_hits: usize,
    pub unresolved: Vec<String>,
    /// Value statements not reached yet from the entry (orphans, once done).
    pub unreached: IndexSet<String>,
    visiting: HashSet<String>,
    cycles: usize,
    /// Memo entries are specific to the lowering mode: a slot in the render tree may be
    /// pending, but the same statement read into state may not. The bool records whether lowering
    /// touched `open`.
    memo: HashMap<(Mode, String), (Lowered, usize, bool)>,
    /// The statements that may be resolved more than once (see [`Ctx::roots`]); None: any.
    reused: Option<HashSet<&'a str>>,
    depth: usize,
    size: usize,
    cut: bool,
}

impl<'a> Ctx<'a> {
    /// `partial`: initial [`Report::partial`] outside any statement; `open`: the statement whose
    /// text needed closing, if it is lowered.
    pub fn new(
        syms: &'a IndexMap<&'a str, &'a Node>,
        lib: &'a Library,
        partial: bool,
        open: Option<&'a str>,
    ) -> Ctx<'a> {
        Ctx {
            syms,
            lib,
            report: Report { errors: Vec::new(), current: None, partial },
            open,
            open_hits: 0,
            unresolved: Vec::new(),
            unreached: IndexSet::new(),
            visiting: HashSet::new(),
            cycles: 0,
            memo: HashMap::new(),
            reused: None,
            depth: 0,
            size: 0,
            cut: false,
        }
    }

    fn cut_off(&mut self, issue: Issue) {
        if !self.cut {
            self.cut = true;
            self.report.push("", "", issue);
        }
    }

    /// Counts a node; false when past the depth or size limit.
    fn enter(&mut self, cost: usize) -> bool {
        self.size += cost;
        if self.size > MAX_SIZE {
            self.cut_off(Issue::TooLarge);
            return false;
        }
        if self.depth >= MAX_DEPTH {
            self.cut_off(Issue::TooDeep);
            return false;
        }
        true
    }

    /// The statements that will be lowered directly (not through a reference). Only a statement
    /// that more than one reference can reach gets memoized: the others are resolved at most
    /// once, so their memo entry, a copy of the whole lowered value, would never be read.
    pub fn roots<'r>(&mut self, roots: impl IntoIterator<Item = &'r str>) {
        self.reused = Some(reused(self.syms, roots));
    }

    /// Runs `f` with problems naming statement `id`, holding enum and required-key checks only
    /// when `id` is the open statement.
    pub fn within<R>(&mut self, id: &str, f: impl FnOnce(&mut Self) -> R) -> R {
        let prev = self.report.current.replace(id.to_string());
        let prev_partial = self.report.partial;
        let is_open = self.open == Some(id);
        self.report.partial = is_open;
        if is_open {
            self.open_hits += 1;
        }
        let out = f(self);
        self.report.current = prev;
        self.report.partial = prev_partial;
        out
    }

    fn resolve(&mut self, name: &str, mode: Mode) -> Lowered {
        let expr = matches!(mode, Mode::Expr(_));
        let target = self.syms.get(name);
        let cycle = self.visiting.contains(name);
        let Some(target) = target.filter(|_| !cycle) else {
            self.cycles += usize::from(cycle);
            self.unresolved.push(name.to_string());
            // A statement not written yet may still arrive; a cycle never resolves.
            return match mode {
                Mode::Expr(At::Slot) if !cycle => Lowered::Node(Node::of(Value::Pending)),
                Mode::Expr(_) => Lowered::Node(Node::Missing(name.to_string())),
                Mode::Render if !cycle => Lowered::Value(Value::Pending),
                _ => Lowered::Value(Value::Null),
            };
        };
        self.unreached.shift_remove(name);
        if let Node::Call(c) = target
            && is_reserved(&c.name)
        {
            let node = Node::Result { name: name.to_string(), mutation: c.name == "Mutation" };
            return if expr { Lowered::Node(node) } else { Lowered::Value(Value::Expr(Box::new(node))) };
        }
        let key = (mode, name.to_string());
        if let Some((size, touched_open)) = self.memo.get(&key).map(|(_, size, touched)| (*size, *touched)) {
            // A reuse costs what the first lowering did: shared references cannot double unseen.
            // Checked before the copy, so a cut-off page copies nothing large.
            if !self.enter(size) {
                return if expr { Lowered::Node(Node::Null) } else { Lowered::Value(Value::Null) };
            }
            if touched_open {
                self.open_hits += 1;
            }
            return self.memo[&key].0.clone();
        }
        self.visiting.insert(name.to_string());
        let size_before = self.size;
        let open_before = self.open_hits;
        let out = self.within(name, |ctx| {
            let before = ctx.unresolved.len();
            let out = if let Mode::Expr(at) = mode {
                Lowered::Node(ctx.expr(target, &HashSet::new(), at))
            } else {
                let mut v = ctx.value(target, mode == Mode::Render);
                if let Value::Element(el) = &mut v {
                    Arc::make_mut(el).statement = Some(name.to_string());
                }
                Lowered::Value(v)
            };
            if ctx.unresolved.len() == before && !ctx.cut && ctx.reused.as_ref().is_none_or(|r| r.contains(name)) {
                ctx.memo.insert(key, (out.clone(), ctx.size - size_before, ctx.open_hits > open_before));
            }
            out
        });
        self.visiting.remove(name);
        out
    }

    fn runtime_call(&self, name: &str) -> bool {
        self.lib.call(name).is_some() || is_reserved(name)
    }

    /// `@Name(args)` of a library function or action: args by param name, literal ones checked.
    /// None when the call is invalid.
    fn call_args(&mut self, name: &str, args: &[Node], kind: Kind) -> Option<Vec<(String, Node)>> {
        let lib = self.lib;
        let params: &[_] = lib.call(name).map_or(&[], |d| &d.params);
        if args.len() > params.len() {
            self.report.push(name, "", Issue::ExcessArgs { declared: params.len(), got: args.len() });
        }
        let mut named: Vec<(String, Node)> =
            params.iter().zip(args).map(|(p, a)| (p.name.clone(), a.clone())).collect();
        let errors_before = self.report.errors.len();
        let mut invalid = false;
        for p in params {
            let at = named.iter().position(|(k, _)| *k == p.name);
            let lit = match at {
                Some(i) => match named[i].1.literal() {
                    Some(v) => v,
                    None => continue,
                },
                None => Value::Null,
            };
            if lit.is_null() {
                if !p.required || p.default.is_some() {
                    continue;
                }
                let signature = Some(signature(name, params));
                let issue =
                    if at.is_some() { Issue::NullRequired { signature } } else { Issue::MissingRequired { signature } };
                self.report.push(name, &format!("/{}", p.name), issue);
                invalid = true;
                continue;
            }
            let Some(schema) = &p.schema else { continue };
            let next = match check(&lit, schema, name, &format!("/{}", p.name), self.lib, &mut self.report) {
                Checked::Same => continue,
                Checked::Changed(v) => Some(v),
                Checked::Invalid => match resolve_invalid(p.required, p.default.clone()) {
                    Resolved::Invalid => {
                        invalid = true;
                        continue;
                    }
                    Resolved::Omit => None,
                    Resolved::Value(v) => Some(v),
                },
            };
            let i = at.expect("a literal came from an arg");
            match next {
                Some(v) => named[i].1 = Node::of(v),
                None => {
                    named.remove(i);
                }
            }
        }
        // An action never runs with a value the model did not write.
        if kind == Kind::Action && self.report.errors.len() > errors_before {
            invalid = true;
        }
        (!invalid).then_some(named)
    }

    /// A library function or action call: its args are computation, never pending.
    fn lower_call(&mut self, call: &Call, scoped: &HashSet<String>) -> Node {
        let open_before = self.open_hits;
        let args: Vec<Node> = call.args.iter().map(|a| self.expr(a, scoped, At::Plain)).collect();
        let lib = self.lib;
        let Some(def) = lib.call(&call.name) else {
            return Node::Call(call.with(args, call.named.clone()));
        };
        // Built-ins read positional args and ignore extras, as in lang-core.
        if def.lazy || def.builtin {
            return Node::Call(call.with(args, call.named.clone()));
        }
        let prev_partial = self.report.partial;
        if self.open_hits > open_before {
            self.report.partial = true;
        }
        let checked = self.call_args(&call.name, &args, def.kind);
        self.report.partial = prev_partial;
        match checked {
            Some(named) => Node::Call(call.with(args, Some(named))),
            // An invalid action is an empty plan.
            None if def.kind == Kind::Action => {
                Node::Call(Call { name: "Action".into(), args: vec![Node::List(Vec::new())], named: None, func: false })
            }
            None => Node::Null,
        }
    }

    /// `@Each(array, var, template)`: the loop variable is in scope inside its template, and the
    /// components the template builds get slots.
    fn lower_each(&mut self, call: &Call, scoped: &HashSet<String>, at: At) -> Option<Node> {
        let def = self.lib.call(&call.name)?;
        if def.kind != Kind::Function || !def.lazy || call.args.len() < 3 {
            return None;
        }
        let var = match &call.args[1] {
            Node::Ref(n) | Node::Str(n) => n.clone(),
            _ => return None,
        };
        let mut inner = scoped.clone();
        inner.insert(var);
        let args = call
            .args
            .iter()
            .enumerate()
            .map(|(i, a)| match i {
                0 => self.expr(a, &inner, At::Plain),
                1 => a.clone(),
                _ => self.expr(a, &inner, at.operand()),
            })
            .collect();
        Some(Node::Call(call.with(args, call.named.clone())))
    }

    /// A node for the runtime: references resolved, library components' args named.
    pub fn expr(&mut self, node: &Node, scoped: &HashSet<String>, at: At) -> Node {
        if !self.enter(1) {
            return Node::Null;
        }
        self.depth += 1;
        let out = self.expr_in(node, scoped, at);
        self.depth -= 1;
        out
    }

    fn expr_in(&mut self, node: &Node, scoped: &HashSet<String>, at: At) -> Node {
        let op = at.operand();
        match node {
            Node::TooDeep => {
                self.cut_off(Issue::TooDeep);
                Node::Null
            }
            Node::Ref(n) if scoped.contains(n) => node.clone(),
            Node::Ref(n) => match self.resolve(n, Mode::Expr(at)) {
                Lowered::Node(n) => n,
                Lowered::Value(v) => Node::of(v),
            },
            Node::Call(call) => {
                if call.func && !self.runtime_call(&call.name) {
                    self.report.push(&call.name, "", Issue::UnknownFunction);
                    return Node::Null;
                }
                if let Some(each) = self.lower_each(call, scoped, at) {
                    return each;
                }
                if self.runtime_call(&call.name) {
                    return self.lower_call(call, scoped);
                }
                let args: Vec<Node> = call.args.iter().map(|a| self.expr(a, scoped, at.args())).collect();
                // A component's args are read by position too (`Eval::call`).
                if let Some(def) = self.lib.component(&call.name) {
                    // `Eval::call` checks no args: one not reached yet is all a slot can tell.
                    let unwritten = def.params.iter().skip(args.len()).any(|p| p.required && p.default.is_none());
                    if at == At::Slot && unwritten {
                        return Node::of(Value::Pending);
                    }
                    return Node::Call(call.with(args, call.named.clone()));
                }
                let available = self.lib.components.keys().cloned().collect();
                self.report.push(&call.name, "", Issue::UnknownComponent { available });
                Node::Call(call.with(args, call.named.clone()))
            }
            Node::List(items) => Node::List(items.iter().map(|i| self.expr(i, scoped, at)).collect()),
            Node::Map(entries) => {
                Node::Map(entries.iter().map(|(k, v)| (k.clone(), self.expr(v, scoped, at))).collect())
            }
            Node::Bin(o, l, r) => Node::Bin(*o, Box::new(self.expr(l, scoped, op)), Box::new(self.expr(r, scoped, op))),
            Node::Not(x) => Node::Not(Box::new(self.expr(x, scoped, op))),
            Node::Neg(x) => Node::Neg(Box::new(self.expr(x, scoped, op))),
            // The branch taken fills the slot the condition sits in.
            Node::Cond(c, t, e) => Node::Cond(
                Box::new(self.expr(c, scoped, op)),
                Box::new(self.expr(t, scoped, at)),
                Box::new(self.expr(e, scoped, at)),
            ),
            Node::Member(o, f) => Node::Member(Box::new(self.expr(o, scoped, op)), f.clone()),
            Node::Index(o, i) => Node::Index(Box::new(self.expr(o, scoped, op)), Box::new(self.expr(i, scoped, op))),
            Node::Assign(t, v) => Node::Assign(t.clone(), Box::new(self.expr(v, scoped, At::Plain))),
            other => other.clone(),
        }
    }

    /// A value: components built and checked, literals plain, the rest kept for the runtime.
    /// Only the tree of a streaming reply can contain pending slots.
    pub fn value(&mut self, node: &Node, pending: bool) -> Value {
        if !self.enter(1) {
            return Value::Null;
        }
        self.depth += 1;
        let out = self.value_in(node, pending);
        self.depth -= 1;
        out
    }

    fn value_in(&mut self, node: &Node, pending: bool) -> Value {
        match node {
            Node::TooDeep => {
                self.cut_off(Issue::TooDeep);
                Value::Null
            }
            Node::Ref(n) => match self.resolve(n, if pending { Mode::Render } else { Mode::Plain }) {
                Lowered::Value(v) => v,
                Lowered::Node(n) => Value::Expr(Box::new(n)),
            },
            Node::Str(s) => Value::Str(s.clone()),
            Node::Num(n) => Value::Num(*n),
            Node::Bool(b) => Value::Bool(*b),
            Node::Null | Node::Missing(_) => Value::Null,
            Node::Lit(v) => (**v).clone(),
            Node::List(items) => {
                let mut out = Vec::new();
                for item in items {
                    if matches!(item, Node::Missing(_)) {
                        continue;
                    }
                    let v = self.value(item, pending);
                    if v.is_null() && matches!(item, Node::Call(_) | Node::Ref(_)) {
                        continue;
                    }
                    out.push(v);
                }
                Value::List(out)
            }
            Node::Map(entries) => {
                Value::Map(entries.iter().map(|(k, v)| (k.clone(), self.value(v, pending))).collect())
            }
            Node::Call(call) => {
                let cycles = self.cycles;
                let v = self.component(call, pending);
                // An unusable component retains its slot only while it might still arrive.
                // Mark it here, so aliases to the component carry the same result.
                if pending
                    && v.is_null()
                    && !self.cut
                    && cycles == self.cycles
                    && !call.func
                    && !self.runtime_call(&call.name)
                {
                    Value::Pending
                } else {
                    v
                }
            }
            other => {
                let at = if pending { At::Slot } else { At::Plain };
                Value::Expr(Box::new(self.expr(other, &HashSet::new(), at)))
            }
        }
    }

    fn component(&mut self, call: &Call, pending: bool) -> Value {
        let name = call.name.as_str();
        if call.func && !self.runtime_call(name) {
            self.report.push(name, "", Issue::UnknownFunction);
            return Value::Null;
        }
        if is_reserved(name) {
            self.report.push(name, "", Issue::InlineReserved);
            return Value::Null;
        }
        if self.runtime_call(name) {
            let empty = HashSet::new();
            let at = if pending { At::Slot } else { At::Plain };
            let node = match self.lower_each(call, &empty, at) {
                Some(each) => each,
                None => self.lower_call(call, &empty),
            };
            return Value::Expr(Box::new(node));
        }
        let lib = self.lib;
        let Some(def) = lib.component(name) else {
            let available = self.lib.components.keys().cloned().collect();
            self.report.push(name, "", Issue::UnknownComponent { available });
            return Value::Null;
        };
        let mut props = Map::with_capacity(def.params.len());
        let mut drop = false;
        for (param, arg) in def.params.iter().zip(&call.args) {
            let open_before = self.open_hits;
            let value = self.value(arg, pending);
            // Checked before it moves into `props`: a copy here would copy the whole subtree.
            // If lowering this arg read the open statement, hold enum and required-key checks on it.
            let prev_partial = self.report.partial;
            if self.open_hits > open_before {
                self.report.partial = true;
            }
            let checked = param
                .schema
                .as_ref()
                .map(|s| check(&value, s, name, &format!("/{}", param.name), lib, &mut self.report));
            self.report.partial = prev_partial;
            // Fold static built-in actions after schema checks so they match dynamic `Value::Expr`
            // during validation and never leak `Value::Plan` into state defaults.
            let value = match value {
                Value::Expr(node) => match static_action(&node, lib) {
                    Some(plan) => Value::Plan(plan),
                    None => Value::Expr(node),
                },
                other => other,
            };
            props.insert(param.name.clone(), value);
            let Some(checked) = checked else { continue };
            match checked {
                Checked::Same => {}
                Checked::Changed(v) => {
                    props.insert(param.name.clone(), v);
                }
                Checked::Invalid => match resolve_invalid(param.required, param.default.clone()) {
                    Resolved::Invalid => drop = true,
                    Resolved::Omit => {
                        props.shift_remove(&param.name);
                    }
                    Resolved::Value(v) => {
                        props.insert(param.name.clone(), v);
                    }
                },
            }
        }
        if call.args.len() > def.params.len() {
            self.report.push(name, "", Issue::ExcessArgs { declared: def.params.len(), got: call.args.len() });
        }
        let mut missing = Vec::new();
        for p in def.params.iter().filter(|p| p.required) {
            if props.get(&p.name).is_none_or(Value::is_null) {
                match &p.default {
                    Some(d) => {
                        props.insert(p.name.clone(), d.clone());
                    }
                    None => missing.push(p),
                }
            }
        }
        if !missing.is_empty() {
            for p in missing {
                let signature = Some(signature(name, &def.params));
                let issue = if props.contains_key(&p.name) {
                    Issue::NullRequired { signature }
                } else {
                    Issue::MissingRequired { signature }
                };
                self.report.push(name, &format!("/{}", p.name), issue);
            }
            return Value::Null;
        }
        if drop {
            return Value::Null;
        }
        let dynamic = props.values().any(dynamic);
        Value::Element(Arc::new(Element {
            name: name.to_string(),
            props,
            statement: None,
            partial: self.report.partial,
            dynamic,
        }))
    }
}

/// The statements more than one reference can reach from `roots`: how many times a statement
/// is lowered is at most whether it is a root plus, for each reference to it, how many times the
/// statement holding that reference is lowered. Counts stop at 2.
fn reused<'a, 'r>(syms: &IndexMap<&'a str, &'a Node>, roots: impl IntoIterator<Item = &'r str>) -> HashSet<&'a str> {
    let n = syms.len();
    let (mut lowered, mut resolved) = (vec![0u8; n], vec![0u8; n]);
    // Each statement's references, by index: found once, when it is first lowered.
    let mut refs: Vec<Option<Vec<usize>>> = vec![None; n];
    // (statement, how many more times it is lowered), worked off a stack: chains can be long.
    let mut work: Vec<(usize, u8)> = roots.into_iter().filter_map(|r| syms.get_index_of(r)).map(|i| (i, 1)).collect();
    while let Some((i, more)) = work.pop() {
        let next = (lowered[i] + more).min(2);
        let more = next - lowered[i];
        lowered[i] = next;
        if more == 0 {
            continue;
        }
        let list = refs[i].get_or_insert_with(|| {
            let mut out = Vec::new();
            syms[i].walk(&mut |node| {
                if let Node::Ref(name) = node
                    && let Some(j) = syms.get_index_of(name.as_str())
                {
                    out.push(j);
                }
            });
            out
        });
        for &j in list.iter() {
            resolved[j] = (resolved[j] + more).min(2);
            work.push((j, more));
        }
    }
    syms.keys().zip(resolved).filter(|(_, r)| *r > 1).map(|(id, _)| *id).collect()
}

/// A built-in action whose plan is already fixed at parse time (literal args, or lazy `@Run`/
/// `@Set`/`@Reset`): lowering it to [`Value::Plan`] lets its enclosing component stay static so
/// `Eval::element` can share it via `Arc` without rebuilding on every chunk.
fn static_action(node: &Node, lib: &Library) -> Option<Plan> {
    let Node::Call(call) = node else { return None };
    let def = lib.call(&call.name)?;
    if !def.builtin || def.kind != Kind::Action {
        return None;
    }
    let step = match call.name.as_str() {
        "Action" => {
            let Some(first) = call.args.first() else { return Some(Plan::default()) };
            let Node::List(items) = first else { return None };
            let mut steps = Vec::new();
            for item in items {
                steps.extend(static_action(item, lib)?.steps);
            }
            return Some(Plan { steps });
        }
        "ToAssistant" => {
            let msg = match call.args.first() {
                None => Value::Null,
                Some(a) => a.literal()?,
            };
            let ctx = match call.args.get(1) {
                None => None,
                Some(a) => Some(a.literal()?),
            };
            let message = if msg.is_null() { String::new() } else { js::to_string(&msg) };
            let context = ctx.filter(|v| !v.is_null());
            Some(Step::ToAssistant { message, context })
        }
        "OpenUrl" => {
            let url = match call.args.first() {
                None => Value::Null,
                Some(a) => a.literal()?,
            };
            let url = if url.is_null() { String::new() } else { js::to_string(&url) };
            Some(Step::OpenUrl { url })
        }
        "Run" => match call.args.first() {
            Some(Node::Result { name, mutation }) => Some(Step::Run { statement: name.clone(), mutation: *mutation }),
            _ => None,
        },
        "Set" => match call.args.as_slice() {
            [Node::State(target), value, ..] => Some(Step::Set { target: target.clone(), value: value.clone() }),
            _ => None,
        },
        "Reset" => {
            let targets: Vec<String> = call
                .args
                .iter()
                .filter_map(|a| match a {
                    Node::State(n) => Some(n.clone()),
                    _ => None,
                })
                .collect();
            (!targets.is_empty()).then_some(Step::Reset { targets })
        }
        _ => return None,
    };
    Some(Plan { steps: step.into_iter().collect() })
}

/// Whether a value still needs evaluating.
pub fn dynamic(v: &Value) -> bool {
    match v {
        Value::Expr(_) => true,
        Value::List(items) => items.iter().any(dynamic),
        Value::Element(el) => el.dynamic,
        // `{steps: […]}` is evaluated too, so data cannot pose as an action.
        Value::Map(m) => matches!(m.get("steps"), Some(Value::List(_))) || m.values().any(dynamic),
        _ => false,
    }
}
