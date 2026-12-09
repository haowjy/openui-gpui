//! Lowering a statement's syntax against the library, in one pass: references resolved (and
//! cycles found), component args named and checked, literals turned into values, and what only
//! the runtime can work out kept as expressions.

use std::collections::{HashMap, HashSet};

use indexmap::{IndexMap, IndexSet};

use crate::library::{Kind, Library, is_reserved};
use crate::schema::{Checked, Issue, Report, Resolved, check, resolve_invalid, signature};
use crate::value::{Call, Element, Map, Node, Value};

/// How deep a lowered value may nest, references followed.
pub const MAX_DEPTH: usize = 200;
/// How many nodes one program may lower to, references followed (each use counts).
pub const MAX_SIZE: usize = 200_000;

#[derive(Clone)]
enum Lowered {
    Value(Value),
    Node(Node),
}

pub struct Ctx<'a> {
    /// The statements' expressions, by name.
    pub syms: &'a IndexMap<&'a str, &'a Node>,
    pub lib: &'a Library,
    pub report: Report,
    pub unresolved: Vec<String>,
    /// Value statements not reached yet from the entry (orphans, once done).
    pub unreached: IndexSet<String>,
    /// More text may arrive: a reference to a statement not written yet is pending, not absent.
    streaming: bool,
    /// How many component args are being lowered, around the current node: pending marks only
    /// go where a renderer draws them, never into state defaults.
    in_component: usize,
    visiting: HashSet<String>,
    /// A statement used many times is lowered once (and reports its errors once), with its size.
    memo: HashMap<(bool, String), (Lowered, usize)>,
    /// The statements that may be resolved more than once (see [`Ctx::roots`]); None: any.
    reused: Option<HashSet<&'a str>>,
    depth: usize,
    size: usize,
    cut: bool,
}

impl<'a> Ctx<'a> {
    /// `partial`: the text needed closing. `streaming`: the stream hasn't ended.
    pub fn new(syms: &'a IndexMap<&'a str, &'a Node>, lib: &'a Library, partial: bool, streaming: bool) -> Ctx<'a> {
        Ctx {
            syms,
            lib,
            report: Report { errors: Vec::new(), current: None, partial },
            unresolved: Vec::new(),
            unreached: IndexSet::new(),
            streaming,
            in_component: 0,
            visiting: HashSet::new(),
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

    /// Runs `f` with problems naming statement `id`.
    pub fn within<R>(&mut self, id: &str, f: impl FnOnce(&mut Self) -> R) -> R {
        let prev = self.report.current.replace(id.to_string());
        let out = f(self);
        self.report.current = prev;
        out
    }

    fn resolve(&mut self, name: &str, expr: bool) -> Lowered {
        let Some(target) = self.syms.get(name).filter(|_| !self.visiting.contains(name)) else {
            self.unresolved.push(name.to_string());
            if expr {
                return Lowered::Node(Node::Missing(name.to_string()));
            }
            // A statement not written yet may still arrive; a cycle never resolves.
            let pending = self.streaming && self.in_component > 0 && !self.syms.contains_key(name);
            return Lowered::Value(if pending { Value::Pending } else { Value::Null });
        };
        self.unreached.shift_remove(name);
        if let Node::Call(c) = target
            && is_reserved(&c.name)
        {
            let node = Node::Result { name: name.to_string(), mutation: c.name == "Mutation" };
            return if expr { Lowered::Node(node) } else { Lowered::Value(Value::Expr(Box::new(node))) };
        }
        let key = (expr, name.to_string());
        if let Some(size) = self.memo.get(&key).map(|(_, size)| *size) {
            // A reuse costs what the first lowering did: shared references cannot double unseen.
            // Checked before the copy, so a cut-off page copies nothing large.
            if !self.enter(size) {
                return if expr { Lowered::Node(Node::Null) } else { Lowered::Value(Value::Null) };
            }
            return self.memo[&key].0.clone();
        }
        self.visiting.insert(name.to_string());
        let size_before = self.size;
        let out = self.within(name, |ctx| {
            let before = ctx.unresolved.len();
            let out = if expr {
                Lowered::Node(ctx.expr(target, &HashSet::new()))
            } else {
                let mut v = ctx.value(target);
                if let Value::Element(el) = &mut v {
                    el.statement = Some(name.to_string());
                }
                Lowered::Value(v)
            };
            if ctx.unresolved.len() == before && !ctx.cut && ctx.reused.as_ref().is_none_or(|r| r.contains(name)) {
                ctx.memo.insert(key, (out.clone(), ctx.size - size_before));
            }
            out
        });
        self.visiting.remove(name);
        out
    }

    /// While streaming, a component written as `node` (a call, or a reference to a component
    /// statement) that lowered to nothing hasn't arrived yet: its statement or a required prop is
    /// still to come. Inside a component it is pending rather than dropped.
    fn unbuilt_component(&self, node: &Node) -> bool {
        if !self.streaming || self.in_component == 0 {
            return false;
        }
        let call = match node {
            Node::Call(c) => c,
            // A cycle never resolves.
            Node::Ref(n) if self.visiting.contains(n) => return false,
            Node::Ref(n) => match self.syms.get(n.as_str()) {
                Some(Node::Call(c)) => c,
                _ => return false,
            },
            _ => return false,
        };
        !call.func && !self.runtime_call(&call.name)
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

    fn lower_call(&mut self, call: &Call, scoped: &HashSet<String>) -> Node {
        let args: Vec<Node> = call.args.iter().map(|a| self.expr(a, scoped)).collect();
        let lib = self.lib;
        let Some(def) = lib.call(&call.name) else {
            return Node::Call(call.with(args, call.named.clone()));
        };
        // A built-in reads its args by position (`Eval::args`): naming them would copy each one.
        if def.lazy || def.builtin {
            return Node::Call(call.with(args, call.named.clone()));
        }
        match self.call_args(&call.name, &args, def.kind) {
            Some(named) => Node::Call(call.with(args, Some(named))),
            // An invalid action is an empty plan.
            None if def.kind == Kind::Action => {
                Node::Call(Call { name: "Action".into(), args: vec![Node::List(Vec::new())], named: None, func: false })
            }
            None => Node::Null,
        }
    }

    /// `@Each(array, var, template)`: the loop variable is in scope inside its template.
    fn lower_each(&mut self, call: &Call, scoped: &HashSet<String>) -> Option<Node> {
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
        let args =
            call.args.iter().enumerate().map(|(i, a)| if i == 1 { a.clone() } else { self.expr(a, &inner) }).collect();
        Some(Node::Call(call.with(args, call.named.clone())))
    }

    /// A node for the runtime: references resolved, library components' args named.
    pub fn expr(&mut self, node: &Node, scoped: &HashSet<String>) -> Node {
        if !self.enter(1) {
            return Node::Null;
        }
        self.depth += 1;
        let out = self.expr_in(node, scoped);
        self.depth -= 1;
        out
    }

    fn expr_in(&mut self, node: &Node, scoped: &HashSet<String>) -> Node {
        match node {
            Node::TooDeep => {
                self.cut_off(Issue::TooDeep);
                Node::Null
            }
            Node::Ref(n) if scoped.contains(n) => node.clone(),
            Node::Ref(n) => match self.resolve(n, true) {
                Lowered::Node(n) => n,
                Lowered::Value(v) => Node::of(v),
            },
            Node::Call(call) => {
                if call.func && !self.runtime_call(&call.name) {
                    self.report.push(&call.name, "", Issue::UnknownFunction);
                    return Node::Null;
                }
                if let Some(each) = self.lower_each(call, scoped) {
                    return each;
                }
                if self.runtime_call(&call.name) {
                    return self.lower_call(call, scoped);
                }
                let args: Vec<Node> = call.args.iter().map(|a| self.expr(a, scoped)).collect();
                // A component's args are read by position too (`Eval::call`).
                if self.lib.component(&call.name).is_some() {
                    return Node::Call(call.with(args, call.named.clone()));
                }
                let available = self.lib.components.keys().cloned().collect();
                self.report.push(&call.name, "", Issue::UnknownComponent { available });
                Node::Call(call.with(args, call.named.clone()))
            }
            Node::List(items) => Node::List(items.iter().map(|i| self.expr(i, scoped)).collect()),
            Node::Map(entries) => Node::Map(entries.iter().map(|(k, v)| (k.clone(), self.expr(v, scoped))).collect()),
            Node::Bin(op, l, r) => Node::Bin(*op, Box::new(self.expr(l, scoped)), Box::new(self.expr(r, scoped))),
            Node::Not(x) => Node::Not(Box::new(self.expr(x, scoped))),
            Node::Neg(x) => Node::Neg(Box::new(self.expr(x, scoped))),
            Node::Cond(c, t, e) => Node::Cond(
                Box::new(self.expr(c, scoped)),
                Box::new(self.expr(t, scoped)),
                Box::new(self.expr(e, scoped)),
            ),
            Node::Member(o, f) => Node::Member(Box::new(self.expr(o, scoped)), f.clone()),
            Node::Index(o, i) => Node::Index(Box::new(self.expr(o, scoped)), Box::new(self.expr(i, scoped))),
            Node::Assign(t, v) => Node::Assign(t.clone(), Box::new(self.expr(v, scoped))),
            other => other.clone(),
        }
    }

    /// A value: components built and checked, literals plain, the rest kept for the runtime.
    pub fn value(&mut self, node: &Node) -> Value {
        if !self.enter(1) {
            return Value::Null;
        }
        self.depth += 1;
        let out = self.value_in(node);
        self.depth -= 1;
        out
    }

    fn value_in(&mut self, node: &Node) -> Value {
        match node {
            Node::TooDeep => {
                self.cut_off(Issue::TooDeep);
                Value::Null
            }
            Node::Ref(n) => match self.resolve(n, false) {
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
                    let v = self.value(item);
                    // A component that was dropped, or an unresolved reference, leaves no hole;
                    // while streaming, one that may still arrive keeps its place as pending.
                    if v.is_null() && matches!(item, Node::Call(_) | Node::Ref(_)) {
                        if self.unbuilt_component(item) {
                            out.push(Value::Pending);
                        }
                        continue;
                    }
                    out.push(v);
                }
                Value::List(out)
            }
            Node::Map(entries) => Value::Map(entries.iter().map(|(k, v)| (k.clone(), self.value(v))).collect()),
            Node::Call(call) => self.component(call),
            other => Value::Expr(Box::new(self.expr(other, &HashSet::new()))),
        }
    }

    fn component(&mut self, call: &Call) -> Value {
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
            let node = match self.lower_each(call, &empty) {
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
        self.in_component += 1;
        for (param, arg) in def.params.iter().zip(&call.args) {
            let mut value = self.value(arg);
            if value.is_null() && self.unbuilt_component(arg) {
                value = Value::Pending;
            }
            // Checked before it moves into `props`: a copy here would copy the whole subtree.
            let checked = param
                .schema
                .as_ref()
                .map(|s| check(&value, s, name, &format!("/{}", param.name), lib, &mut self.report));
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
        self.in_component -= 1;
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
        Value::Element(Box::new(Element {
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
