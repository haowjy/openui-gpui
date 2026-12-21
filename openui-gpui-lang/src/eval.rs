//! Evaluation (spec §3, §6.3): expressions to values, action props to plans, a parsed tree to a
//! tree of plain props ready to draw.

use std::cell::RefCell;
use std::sync::Arc;

use crate::builtins;
use crate::js::{self, loose_eq, to_number, truthy};
use crate::library::{Kind, Library};
use crate::parse::Parsed;
use crate::problem::{Problem, Source};
use crate::schema::{Checked, Report, check};
use crate::value::{Call, Element, Map, Node, Op, Plan, Step, Value};

/// What the evaluator asks of the page it runs in.
pub trait Host {
    /// A `$name`'s value (null when unset).
    fn state(&self, name: &str) -> Value;
    /// A query's or mutation's result by statement name.
    fn result(&self, name: &str) -> Value;
    /// Runs one of the library's functions.
    fn function(&self, name: &str, _args: &Map) -> Result<Value, String> {
        Err(format!("no implementation of @{name}"))
    }
}

/// Where a runtime problem is reported: the component and prop being worked out.
#[derive(Clone, Default)]
struct At {
    component: String,
    statement: Option<String>,
    prop: String,
}

/// How many steps one evaluation may take (an `@Each` over an `@Each` adds up fast).
pub const MAX_STEPS: usize = 1_000_000;

pub struct Eval<'a> {
    pub lib: &'a Library,
    pub host: &'a dyn Host,
    steps: std::cell::Cell<usize>,
    locals: RefCell<Vec<(String, Value)>>,
    at: RefCell<At>,
    pub problems: RefCell<Vec<Problem>>,
}

impl<'a> Eval<'a> {
    pub fn new(lib: &'a Library, host: &'a dyn Host) -> Eval<'a> {
        Eval {
            lib,
            host,
            steps: std::cell::Cell::new(0),
            locals: RefCell::new(Vec::new()),
            at: RefCell::new(At::default()),
            problems: RefCell::new(Vec::new()),
        }
    }

    fn report(&self, message: String) {
        let at = self.at.borrow();
        let mut p = Problem::new(
            Source::Runtime,
            "runtime-error",
            format!("Evaluating prop \"{}\" on {} failed: {message}", at.prop, at.component),
        );
        p.component = Some(at.component.clone()).filter(|c| !c.is_empty());
        p.statement_id = at.statement.clone();
        p.hint = Some(format!("Check the expression used for prop \"{}\"", at.prop));
        self.problems.borrow_mut().push(p);
    }

    fn resolve(&self, name: &str) -> Value {
        if let Some((_, v)) = self.locals.borrow().iter().rev().find(|(n, _)| n == name) {
            return v.clone();
        }
        self.host.result(name)
    }

    /// A node's value. `schema`: component props are worked out as the tree's are (bindings
    /// made, state read).
    /// Counts a step; false once past the budget (reported once).
    fn step(&self) -> bool {
        let n = self.steps.get() + 1;
        self.steps.set(n);
        if n == MAX_STEPS + 1 {
            let mut p =
                Problem::new(Source::Runtime, "too-large", "The page took too long to work out; the rest is left out");
            p.hint = Some("Use smaller lists, and fewer nested @Each".into());
            self.problems.borrow_mut().push(p);
        }
        n <= MAX_STEPS
    }

    pub fn eval(&self, node: &Node, schema: bool) -> Value {
        if !self.step() {
            return Value::Null;
        }
        match node {
            Node::TooDeep => Value::Null,
            Node::Str(s) => Value::Str(s.clone()),
            Node::Num(n) => Value::Num(*n),
            Node::Bool(b) => Value::Bool(*b),
            Node::Null | Node::Missing(_) => Value::Null,
            Node::Lit(v) => (**v).clone(),
            Node::State(n) => self.host.state(n),
            Node::Ref(n) => self.resolve(n),
            Node::Result { name, .. } => self.resolve(name),
            Node::List(items) => Value::List(items.iter().map(|i| self.eval(i, false)).collect()),
            Node::Map(entries) => Value::Map(entries.iter().map(|(k, v)| (k.clone(), self.eval(v, false))).collect()),
            Node::Call(call) => self.call(call, schema),
            Node::Bin(Op::And, l, r) => {
                let left = self.eval(l, false);
                if truthy(&left) { self.eval(r, false) } else { left }
            }
            Node::Bin(Op::Or, l, r) => {
                let left = self.eval(l, false);
                if truthy(&left) { left } else { self.eval(r, false) }
            }
            Node::Bin(op, l, r) => binary(*op, &self.eval(l, false), &self.eval(r, false)),
            Node::Not(x) => Value::Bool(!truthy(&self.eval(x, false))),
            Node::Neg(x) => Value::Num(-to_number(&self.eval(x, false))),
            Node::Cond(c, t, e) => {
                if truthy(&self.eval(c, false)) {
                    self.eval(t, false)
                } else {
                    self.eval(e, false)
                }
            }
            Node::Member(o, f) => member(&self.eval(o, false), f),
            Node::Index(o, i) => index(&self.eval(o, false), &self.eval(i, false)),
            Node::Assign(target, expr) => Value::Assign { target: target.clone(), expr: Arc::new((**expr).clone()) },
        }
    }

    fn args(&self, call: &Call) -> Map {
        match &call.named {
            Some(named) => named.iter().map(|(k, n)| (k.clone(), self.eval(n, false))).collect(),
            None => self
                .lib
                .call(&call.name)
                .map(|d| d.params.iter().zip(&call.args).map(|(p, a)| (p.name.clone(), self.eval(a, false))).collect())
                .unwrap_or_default(),
        }
    }

    fn call(&self, call: &Call, schema: bool) -> Value {
        let name = call.name.as_str();
        let def = self.lib.call(name);
        if let Some(def) = def.filter(|d| d.builtin && d.kind == Kind::Function) {
            if def.lazy {
                return self.each(&call.args, schema);
            }
            return builtins::call(name, &self.args(call)).unwrap_or(Value::Null);
        }
        if def.is_some_and(|d| d.builtin && d.kind == Kind::Action) {
            return Value::Plan(self.action(call));
        }
        if let Some(def) = self.lib.function(name) {
            let Some(args) = self.library_args(call, def.params_schema.as_ref()) else { return Value::Null };
            let checked = self.check_value(Value::Map(args), def.params_schema.as_ref(), name, "");
            let Some(Value::Map(args)) = checked else { return Value::Null };
            let result = match self.host.function(name, &args) {
                Ok(v) => v,
                Err(e) => {
                    self.report(format!("@{name} threw: {e}"));
                    return Value::Null;
                }
            };
            return self.check_value(result, def.returns.as_ref(), name, "/returns").unwrap_or(Value::Null);
        }
        if let Some(def) = self.lib.action(name) {
            // Any invalid arg is an empty plan, even an optional one with a default.
            let Some(args) = self.library_args(call, def.params_schema.as_ref()) else {
                return Value::Plan(Plan::default());
            };
            let mut report = Report::default();
            let params = match def.params_schema.as_ref() {
                Some(schema) => {
                    let value = Value::Map(args.clone());
                    match check(&value, schema, name, "", self.lib, &mut report) {
                        Checked::Same => value,
                        Checked::Changed(v) => v,
                        Checked::Invalid => Value::Null,
                    }
                }
                None => Value::Map(args),
            };
            for p in &report.errors {
                self.report(format!("@{name}: {}", p.message));
            }
            return match params {
                Value::Map(params) if report.errors.is_empty() => {
                    Value::Plan(Plan { steps: vec![Step::Custom { name: name.to_string(), params }] })
                }
                _ => Value::Plan(Plan::default()),
            };
        }
        if let Some(component) = self.lib.component(name) {
            let mut props = Map::with_capacity(component.params.len().min(call.args.len()));
            for (param, val) in component.params.iter().zip(&call.args) {
                let v = match val {
                    Node::State(n) if param.bindable && schema => Value::Bind(n.clone()),
                    Node::State(n) if schema => self.host.state(n),
                    Node::State(_) => Value::Expr(Box::new(val.clone())),
                    Node::Assign(target, expr) if param.bindable && schema => {
                        Value::Assign { target: target.clone(), expr: Arc::new((**expr).clone()) }
                    }
                    Node::Assign(target, _) if schema => self.host.state(target),
                    other => self.eval(other, schema),
                };
                props.insert(param.name.clone(), v);
            }
            let mut el = Element { name: name.to_string(), props, statement: None, partial: false, dynamic: true };
            if schema {
                for v in el.props.values_mut() {
                    match v {
                        Value::Element(inner) => *inner = self.element(inner),
                        Value::List(items) => {
                            for item in items {
                                if let Value::Element(inner) = item {
                                    *inner = self.element(inner);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            return Value::Element(Arc::new(el));
        }
        Value::Null
    }

    /// A library call's args by name; an explicit null for an optional param is left out, so
    /// its default applies. None when a required one is null with no default.
    fn library_args(&self, call: &Call, params: Option<&serde_json::Value>) -> Option<Map> {
        let empty = serde_json::Map::new();
        let props = params.and_then(|p| p.get("properties")).and_then(|p| p.as_object()).unwrap_or(&empty);
        let required: Vec<&str> = params
            .and_then(|p| p.get("required"))
            .and_then(|r| r.as_array())
            .map(|r| r.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        let named: Vec<(String, Node)> = match &call.named {
            Some(n) => n.clone(),
            None => props.keys().cloned().zip(call.args.iter().cloned()).collect(),
        };
        let mut args: Map = named.into_iter().map(|(k, n)| (k, self.eval(&n, false))).collect();
        args.retain(|k, v| !v.is_null() || required.contains(&k.as_str()));
        let misses = required.iter().any(|k| {
            args.get(*k).is_none_or(Value::is_null) && props.get(*k).and_then(crate::library::default_of).is_none()
        });
        (!misses).then_some(args)
    }

    /// `value` checked against `schema`; problems reported. None when invalid.
    fn check_value(&self, value: Value, schema: Option<&serde_json::Value>, name: &str, path: &str) -> Option<Value> {
        let Some(schema) = schema else { return Some(value) };
        let mut report = Report::default();
        let out = match check(&value, schema, name, path, self.lib, &mut report) {
            Checked::Same => Some(value),
            Checked::Changed(v) => Some(v),
            Checked::Invalid => None,
        };
        for p in &report.errors {
            self.report(format!("@{name}: {}", p.message));
        }
        out
    }

    /// A built-in action as a one-step plan; an invalid one an empty plan; `Action([…])` flattened.
    fn action(&self, call: &Call) -> Plan {
        let step = match call.name.as_str() {
            "Action" => {
                let list = call.args.first().map_or(Value::List(Vec::new()), |a| self.eval(a, false));
                let steps = match list {
                    Value::List(items) => items
                        .into_iter()
                        .flat_map(|v| match v {
                            Value::Plan(p) => p.steps,
                            _ => Vec::new(),
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                return Plan { steps };
            }
            "ToAssistant" => {
                let args = self.args(call);
                let message = match args.get("message") {
                    None | Some(Value::Null) => String::new(),
                    Some(v) => js::to_string(v),
                };
                let context = args.get("context").filter(|v| !v.is_null()).cloned();
                Some(Step::ToAssistant { message, context })
            }
            "OpenUrl" => {
                let url = match self.args(call).get("url") {
                    None | Some(Value::Null) => String::new(),
                    Some(v) => js::to_string(v),
                };
                Some(Step::OpenUrl { url })
            }
            "Run" => match call.args.first() {
                Some(Node::Result { name, mutation }) => {
                    Some(Step::Run { statement: name.clone(), mutation: *mutation })
                }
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
            _ => None,
        };
        Plan { steps: step.into_iter().collect() }
    }

    /// `@Each(array, var, template)`: the template once per element, the element put in first so
    /// an action in it captures its own.
    fn each(&self, args: &[Node], schema: bool) -> Value {
        if args.len() < 3 {
            return Value::List(Vec::new());
        }
        let Value::List(items) = self.eval(&args[0], false) else { return Value::List(Vec::new()) };
        let var = match &args[1] {
            Node::Ref(n) | Node::Str(n) => n.clone(),
            _ => return Value::List(Vec::new()),
        };
        let out = items
            .into_iter()
            .map(|item| {
                let template = substitute(&args[2], &var, &item);
                self.locals.borrow_mut().push((var.clone(), item));
                let r = self.eval(&template, schema);
                self.locals.borrow_mut().pop();
                match r {
                    Value::Element(el) if schema => Value::Element(self.element(&el)),
                    r => r,
                }
            })
            .collect();
        Value::List(out)
    }

    /// A component's props worked out: bindings kept on bindable props, everything else a plain
    /// value. Static subtrees are returned shared without cloning.
    pub fn element(&self, el: &Arc<Element>) -> Arc<Element> {
        if !el.dynamic || !self.step() {
            return Arc::clone(el);
        }
        let component = self.lib.component(&el.name);
        let mut props = Map::with_capacity(el.props.len());
        for (key, value) in &el.props {
            let v = match value {
                Value::Null | Value::Bool(_) | Value::Num(_) | Value::Str(_) | Value::Plan(_) | Value::Pending => {
                    value.clone()
                }
                Value::Element(child) => Value::Element(self.element(child)),
                _ => {
                    let bindable =
                        component.and_then(|c| c.params.iter().find(|p| p.name == *key)).is_some_and(|p| p.bindable);
                    self.prop(value, bindable, el, key)
                }
            };
            props.insert(key.clone(), v);
        }
        // Field by field: `..el.clone()` would copy the old props (the whole subtree) to drop them.
        Arc::new(Element {
            name: el.name.clone(),
            props,
            statement: el.statement.clone(),
            partial: el.partial,
            dynamic: el.dynamic,
        })
    }

    fn prop(&self, value: &Value, bindable: bool, el: &Element, key: &str) -> Value {
        match value {
            Value::Bind(target) | Value::Assign { target, .. } if !bindable => self.host.state(target),
            Value::Expr(node) => {
                if let (Node::State(n), true) = (&**node, bindable) {
                    return Value::Bind(n.clone());
                }
                let prev = self.at.replace(At {
                    component: el.name.clone(),
                    statement: el.statement.clone(),
                    prop: key.to_string(),
                });
                let evaluated = self.eval(node, true);
                self.at.replace(prev);
                match evaluated {
                    Value::Element(child) => Value::Element(self.element(&child)),
                    Value::List(items) => Value::List(
                        items
                            .into_iter()
                            .map(|i| match i {
                                Value::Element(child) => Value::Element(self.element(&child)),
                                i => i,
                            })
                            .collect(),
                    ),
                    Value::Bind(target) | Value::Assign { target, .. } if !bindable => self.host.state(&target),
                    r => r,
                }
            }
            Value::List(items) => Value::List(items.iter().map(|v| self.prop(v, bindable, el, key)).collect()),
            Value::Element(child) => Value::Element(self.element(child)),
            Value::Map(m) if m.values().any(Value::is_object) => {
                Value::Map(m.iter().map(|(k, v)| (k.clone(), self.prop(v, bindable, el, key))).collect())
            }
            v => v.clone(),
        }
    }

    /// The entry's tree, worked out; None when nothing renders.
    pub fn root(&self, parsed: &Parsed) -> Option<Arc<Element>> {
        if let Some(root) = &parsed.root {
            return Some(self.element(root));
        }
        let expr = parsed.root_expr.as_ref()?;
        match self.eval(expr, true) {
            Value::Element(el) => Some(self.element(&el)),
            _ => {
                let mut p = Problem::new(Source::Runtime, "no-root", "root does not evaluate to a component");
                p.statement_id = Some("root".into());
                self.problems.borrow_mut().push(p);
                None
            }
        }
    }
}

fn binary(op: Op, l: &Value, r: &Value) -> Value {
    match op {
        Op::Add => {
            if matches!(l, Value::Str(_)) || matches!(r, Value::Str(_)) {
                let text = |v: &Value| if v.is_null() { String::new() } else { js::to_string(v) };
                Value::Str(text(l) + &text(r))
            } else {
                Value::Num(to_number(l) + to_number(r))
            }
        }
        Op::Sub => Value::Num(to_number(l) - to_number(r)),
        Op::Mul => Value::Num(to_number(l) * to_number(r)),
        Op::Div => Value::Num(if to_number(r) == 0.0 { 0.0 } else { to_number(l) / to_number(r) }),
        Op::Rem => Value::Num(if to_number(r) == 0.0 { 0.0 } else { to_number(l) % to_number(r) }),
        Op::Eq => Value::Bool(loose_eq(l, r)),
        Op::Ne => Value::Bool(!loose_eq(l, r)),
        Op::Gt => Value::Bool(to_number(l) > to_number(r)),
        Op::Lt => Value::Bool(to_number(l) < to_number(r)),
        Op::Ge => Value::Bool(to_number(l) >= to_number(r)),
        Op::Le => Value::Bool(to_number(l) <= to_number(r)),
        Op::And | Op::Or => Value::Null,
    }
}

/// `v[key]` as JS reads a property, null when absent.
fn property(v: &Value, key: &str) -> Value {
    match v {
        Value::Map(m) => m.get(key).cloned().unwrap_or(Value::Null),
        Value::List(items) => match key {
            "length" => Value::Num(items.len() as f64),
            k => k.parse::<usize>().ok().and_then(|i| items.get(i)).cloned().unwrap_or(Value::Null),
        },
        Value::Str(s) => match key {
            "length" => Value::Num(js::utf16_len(s) as f64),
            k => k.parse::<usize>().ok().and_then(|i| js::utf16_at(s, i)).map_or(Value::Null, Value::Str),
        },
        _ => Value::Null,
    }
}

/// `a.b` (spec §3.3): on a list, the field of every element.
fn member(obj: &Value, field: &str) -> Value {
    match obj {
        Value::List(items) if field != "length" => Value::List(items.iter().map(|i| property(i, field)).collect()),
        // A component instance acts like an object without fields.
        Value::Element(_) => Value::Null,
        v => property(v, field),
    }
}

/// `a[i]`: lists by number, objects by string key.
fn index(obj: &Value, idx: &Value) -> Value {
    if obj.is_null() || idx.is_null() {
        return Value::Null;
    }
    match obj {
        Value::List(items) => {
            let i = to_number(idx);
            if i >= 0.0 && i.fract() == 0.0 {
                items.get(i as usize).cloned().unwrap_or(Value::Null)
            } else {
                Value::Null
            }
        }
        Value::Element(_) => Value::Null,
        v => property(v, &js::to_string(idx)),
    }
}

/// `node` with loop variable `var` replaced by `value`, so a deferred action keeps it.
fn substitute(node: &Node, var: &str, value: &Value) -> Node {
    let sub = |n: &Node| substitute(n, var, value);
    match node {
        Node::Ref(n) if n == var => Node::of(value.clone()),
        Node::Member(o, f) => {
            let o = sub(o);
            if let Node::Map(entries) = &o
                && let Some((_, v)) = entries.iter().find(|(k, _)| k == f)
            {
                return v.clone();
            }
            Node::Member(Box::new(o), f.clone())
        }
        Node::Index(o, i) => Node::Index(Box::new(sub(o)), Box::new(sub(i))),
        Node::Bin(op, l, r) => Node::Bin(*op, Box::new(sub(l)), Box::new(sub(r))),
        Node::Not(x) => Node::Not(Box::new(sub(x))),
        Node::Neg(x) => Node::Neg(Box::new(sub(x))),
        Node::Cond(c, t, e) => Node::Cond(Box::new(sub(c)), Box::new(sub(t)), Box::new(sub(e))),
        Node::List(items) => Node::List(items.iter().map(sub).collect()),
        Node::Map(entries) => Node::Map(entries.iter().map(|(k, v)| (k.clone(), sub(v))).collect()),
        Node::Call(call) => Node::Call(call.with(
            call.args.iter().map(sub).collect(),
            call.named.as_ref().map(|n| n.iter().map(|(k, v)| (k.clone(), sub(v))).collect()),
        )),
        Node::Assign(t, v) => Node::Assign(t.clone(), Box::new(sub(v))),
        other => other.clone(),
    }
}
