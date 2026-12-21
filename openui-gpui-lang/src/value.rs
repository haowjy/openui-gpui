//! Values (spec §3.1) and the syntax tree they come from.

use std::sync::Arc;

use indexmap::IndexMap;

/// An object's fields, in the order written.
pub type Map = IndexMap<String, Value>;

/// A value: what a statement, a prop or an expression gives.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    List(Vec<Value>),
    Map(Map),
    /// A component instance. Shared so static subtrees are reused across evaluations without cloning.
    Element(Arc<Element>),
    /// What the runtime still has to work out: a `$name`, a query's result, a built-in call. Only
    /// in a parsed tree, before evaluation.
    Expr(Box<Node>),
    /// What an action prop holds: its steps, run in order on a click.
    Plan(Plan),
    /// A two-way binding of a bindable prop to a `$name` (spec §5.2).
    Bind(String),
    /// A two-way binding with a transform expression: `$target = expr($value)`.
    Assign {
        target: String,
        expr: Arc<Node>,
    },
    /// Not arrived yet: a component prop or list item refers to a statement the stream hasn't
    /// written. Only while streaming; a complete program has none. A host draws a placeholder.
    Pending,
}

impl Value {
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    pub fn is_pending(&self) -> bool {
        matches!(self, Value::Pending)
    }

    /// The `$name` target of a binding (`Value::Bind` or `Value::Assign`).
    pub fn binding_target(&self) -> Option<&str> {
        match self {
            Value::Bind(target) | Value::Assign { target, .. } => Some(target),
            _ => None,
        }
    }

    /// A list, an object, a component, a plan or a binding: JS's `typeof … === "object"`.
    pub fn is_object(&self) -> bool {
        matches!(
            self,
            Value::List(_)
                | Value::Map(_)
                | Value::Element(_)
                | Value::Expr(_)
                | Value::Plan(_)
                | Value::Bind(_)
                | Value::Assign { .. }
        )
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    /// From JSON (a schema's default, a tool's result, saved state).
    pub fn from_json(json: &serde_json::Value) -> Value {
        match json {
            serde_json::Value::Null => Value::Null,
            serde_json::Value::Bool(b) => Value::Bool(*b),
            serde_json::Value::Number(n) => Value::Num(n.as_f64().unwrap_or(0.0)),
            serde_json::Value::String(s) => Value::Str(s.clone()),
            serde_json::Value::Array(items) => Value::List(items.iter().map(Value::from_json).collect()),
            serde_json::Value::Object(fields) => {
                Value::Map(fields.iter().map(|(k, v)| (k.clone(), Value::from_json(v))).collect())
            }
        }
    }

    /// As JSON, as `JSON.stringify` writes it: NaN and infinities are null; a component is its
    /// type and props; an unevaluated expression or a pending value is null.
    pub fn to_json(&self) -> serde_json::Value {
        use serde_json::Value as J;
        match self {
            Value::Null | Value::Expr(_) | Value::Pending => J::Null,
            Value::Bool(b) => J::Bool(*b),
            // Whole numbers as integers, as JSON.stringify writes them.
            Value::Num(n) if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 => J::from(*n as i64),
            Value::Num(n) => serde_json::Number::from_f64(*n).map(J::Number).unwrap_or(J::Null),
            Value::Str(s) => J::String(s.clone()),
            Value::List(items) => J::Array(items.iter().map(Value::to_json).collect()),
            Value::Map(fields) => J::Object(fields.iter().map(|(k, v)| (k.clone(), v.to_json())).collect()),
            Value::Element(el) => serde_json::json!({
                "type": el.name,
                "props": J::Object(el.props.iter().map(|(k, v)| (k.clone(), v.to_json())).collect()),
            }),
            Value::Plan(plan) => serde_json::json!({ "steps": plan.steps.len() }),
            Value::Bind(target) | Value::Assign { target, .. } => serde_json::json!({ "$binding": target }),
        }
    }
}

/// A component instance: its type and named props.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    pub name: String,
    pub props: Map,
    /// The statement it was written as, when it has one.
    pub statement: Option<String>,
    /// Written in the statement whose text needed closing (still streaming), not in a
    /// finished statement it refers to.
    pub partial: bool,
    /// Some prop needs evaluating.
    pub dynamic: bool,
}

/// What an action prop runs (spec §6.3).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub steps: Vec<Step>,
}

/// One action.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// `@Run(ref)`: run a mutation, or fetch a query again.
    Run { statement: String, mutation: bool },
    /// `@ToAssistant(message, context?)`.
    ToAssistant { message: String, context: Option<Value> },
    /// `@OpenUrl(url)`.
    OpenUrl { url: String },
    /// `@Set($name, value)`: the value is worked out when the action runs.
    Set { target: String, value: Node },
    /// `@Reset($a, $b, …)`.
    Reset { targets: Vec<String> },
    /// A library action, `@Name(args)`: its params by name.
    Custom { name: String, params: Map },
}

/// An expression as written (spec §1.5), with references resolved after materializing.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    /// A component, built-in, function, action or reserved call.
    Call(Call),
    Str(String),
    Num(f64),
    Bool(bool),
    Null,
    List(Vec<Node>),
    Map(Vec<(String, Node)>),
    /// A statement by name.
    Ref(String),
    /// A reference that did not resolve.
    Missing(String),
    /// `$name`.
    State(String),
    /// A query's or a mutation's result.
    Result {
        name: String,
        mutation: bool,
    },
    Bin(Op, Box<Node>, Box<Node>),
    Not(Box<Node>),
    Neg(Box<Node>),
    Cond(Box<Node>, Box<Node>, Box<Node>),
    Member(Box<Node>, String),
    Index(Box<Node>, Box<Node>),
    /// `$name = value` inside an expression.
    Assign(String, Box<Node>),
    /// A value put in place of a loop variable (`@Each`).
    Lit(Box<Value>),
    /// Nesting cut off at the depth limit.
    TooDeep,
}

/// A call.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub name: String,
    pub args: Vec<Node>,
    /// The args by param name, checked, once lowering knows a library function or action.
    /// Components and built-ins have none: they read `args` by position.
    pub named: Option<Vec<(String, Node)>>,
    /// Written with `@` and not a built-in: a library function or action.
    pub func: bool,
}

impl Call {
    /// This call with `args` and `named` in place of its own. Copies only the name:
    /// `Call { args, ..call.clone() }` would copy the old args, the whole subtree, to drop them.
    pub fn with(&self, args: Vec<Node>, named: Option<Vec<(String, Node)>>) -> Call {
        Call { name: self.name.clone(), args, named, func: self.func }
    }
}

/// A binary operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Gt,
    Lt,
    Ge,
    Le,
    And,
    Or,
}

impl Op {
    pub fn text(self) -> &'static str {
        match self {
            Op::Add => "+",
            Op::Sub => "-",
            Op::Mul => "*",
            Op::Div => "/",
            Op::Rem => "%",
            Op::Eq => "==",
            Op::Ne => "!=",
            Op::Gt => ">",
            Op::Lt => "<",
            Op::Ge => ">=",
            Op::Le => "<=",
            Op::And => "&&",
            Op::Or => "||",
        }
    }

    pub fn precedence(self) -> u8 {
        match self {
            Op::Or => 2,
            Op::And => 3,
            Op::Eq | Op::Ne => 4,
            Op::Gt | Op::Lt | Op::Ge | Op::Le => 5,
            Op::Add | Op::Sub => 6,
            Op::Mul | Op::Div | Op::Rem => 7,
        }
    }
}

impl Node {
    /// Every node in the tree, this one first.
    pub fn walk(&self, visit: &mut dyn FnMut(&Node)) {
        visit(self);
        match self {
            Node::Call(call) => {
                call.args.iter().for_each(|a| a.walk(visit));
                if let Some(named) = &call.named {
                    named.iter().for_each(|(_, a)| a.walk(visit));
                }
            }
            Node::List(items) => items.iter().for_each(|a| a.walk(visit)),
            Node::Map(entries) => entries.iter().for_each(|(_, a)| a.walk(visit)),
            Node::Bin(_, l, r) => {
                l.walk(visit);
                r.walk(visit);
            }
            Node::Not(x) | Node::Neg(x) | Node::Member(x, _) | Node::Assign(_, x) => x.walk(visit),
            Node::Cond(c, t, e) => {
                c.walk(visit);
                t.walk(visit);
                e.walk(visit);
            }
            Node::Index(o, i) => {
                o.walk(visit);
                i.walk(visit);
            }
            _ => {}
        }
    }

    /// A literal's value, when the node is one (lists and objects of literals too).
    pub fn literal(&self) -> Option<Value> {
        Some(match self {
            Node::Str(s) => Value::Str(s.clone()),
            Node::Num(n) => Value::Num(*n),
            Node::Bool(b) => Value::Bool(*b),
            Node::Null => Value::Null,
            Node::List(items) => Value::List(items.iter().map(Node::literal).collect::<Option<_>>()?),
            Node::Map(entries) => {
                Value::Map(entries.iter().map(|(k, v)| Some((k.clone(), v.literal()?))).collect::<Option<_>>()?)
            }
            _ => return None,
        })
    }

    /// A node for a value.
    pub fn of(value: Value) -> Node {
        match value {
            Value::Null => Node::Null,
            Value::Str(s) => Node::Str(s),
            Value::Num(n) => Node::Num(n),
            Value::Bool(b) => Node::Bool(b),
            Value::List(items) => Node::List(items.into_iter().map(Node::of).collect()),
            Value::Map(fields) => Node::Map(fields.into_iter().map(|(k, v)| (k, Node::of(v))).collect()),
            Value::Expr(node) => *node,
            other => Node::Lit(Box::new(other)),
        }
    }
}
