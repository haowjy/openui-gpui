//! A tree back to source text (spec §9.2): the entry first, every other named component as its
//! own statement (children before parents), props by position with trailing optional nulls
//! trimmed, then state.

use indexmap::IndexMap;

use crate::js;
use crate::library::Library;
use crate::value::{Element, Map, Node, Plan, Step, Value};

fn key(k: &str) -> String {
    let plain = k.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
    if plain { k.to_string() } else { serde_json::to_string(k).unwrap_or_default() }
}

fn string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// An expression's source.
pub fn node(n: &Node, lib: &Library) -> String {
    match n {
        Node::Str(s) => string(s),
        Node::Num(x) => js::number_to_string(*x),
        Node::Bool(b) => b.to_string(),
        Node::Null => "null".into(),
        Node::Missing(name) | Node::Ref(name) | Node::State(name) => name.clone(),
        Node::Result { name, .. } => name.clone(),
        Node::List(items) => format!("[{}]", items.iter().map(|i| node(i, lib)).collect::<Vec<_>>().join(", ")),
        Node::Map(entries) => format!(
            "{{{}}}",
            entries.iter().map(|(k, v)| format!("{}: {}", key(k), node(v, lib))).collect::<Vec<_>>().join(", ")
        ),
        Node::Bin(op, l, r) => {
            let p = op.precedence();
            format!("{} {} {}", operand(l, p, lib), op.text(), operand(r, p + 1, lib))
        }
        Node::Not(x) => format!("!{}", operand(x, 8, lib)),
        Node::Neg(x) => format!("-{}", operand(x, 8, lib)),
        Node::Cond(c, t, e) => format!("{} ? {} : {}", operand(c, 2, lib), operand(t, 2, lib), operand(e, 2, lib)),
        Node::Member(o, f) => format!("{}.{f}", operand(o, 9, lib)),
        Node::Index(o, i) => format!("{}[{}]", operand(o, 9, lib), node(i, lib)),
        Node::Assign(t, v) => format!("{t} = {}", node(v, lib)),
        Node::Call(c) => {
            let args = c.args.iter().map(|a| node(a, lib)).collect::<Vec<_>>().join(", ");
            if lib.call(&c.name).is_some() && c.name != "Action" {
                format!("@{}({args})", c.name)
            } else {
                format!("{}({args})", c.name)
            }
        }
        Node::Lit(v) => value(v, lib, &mut IndexMap::new()),
        Node::TooDeep => "null".into(),
    }
}

fn operand(n: &Node, min: u8, lib: &Library) -> String {
    let p = match n {
        Node::Cond(..) => 1,
        Node::Bin(op, ..) => op.precedence(),
        Node::Not(_) | Node::Neg(_) => 8,
        _ => 10,
    };
    let inner = node(n, lib);
    if p < min { format!("({inner})") } else { inner }
}

fn step(s: &Step, lib: &Library) -> String {
    match s {
        Step::Run { statement, .. } => format!("@Run({statement})"),
        Step::ToAssistant { message, context: None } => format!("@ToAssistant({})", string(message)),
        Step::ToAssistant { message, context: Some(c) } => {
            format!("@ToAssistant({}, {})", string(message), value(c, lib, &mut IndexMap::new()))
        }
        Step::OpenUrl { url } => format!("@OpenUrl({})", string(url)),
        Step::Set { target, value: v } => format!("@Set({target}, {})", node(v, lib)),
        Step::Reset { targets } => format!("@Reset({})", targets.join(", ")),
        Step::Custom { name, params } => {
            let keys: Vec<String> = lib
                .action(name)
                .map(|a| a.params.iter().map(|p| p.name.clone()).collect())
                .unwrap_or_else(|| params.keys().cloned().collect());
            let args: Vec<String> = keys
                .iter()
                .map(|k| params.get(k).map_or("null".into(), |v| value(v, lib, &mut IndexMap::new())))
                .collect();
            format!("@{name}({})", args.join(", "))
        }
    }
}

fn plan(p: &Plan, lib: &Library) -> String {
    match p.steps.as_slice() {
        [one] => step(one, lib),
        steps => format!("Action([{}])", steps.iter().map(|s| step(s, lib)).collect::<Vec<_>>().join(", ")),
    }
}

fn value(v: &Value, lib: &Library, named: &mut IndexMap<String, String>) -> String {
    match v {
        Value::Null | Value::Pending => "null".into(),
        Value::Str(s) => string(s),
        Value::Num(n) => js::number_to_string(*n),
        Value::Bool(b) => b.to_string(),
        Value::Element(el) => match &el.statement {
            Some(id) => {
                if !named.contains_key(id) {
                    let text = element(el, lib, named);
                    named.insert(id.clone(), format!("{id} = {text}"));
                }
                id.clone()
            }
            None => element(el, lib, named),
        },
        Value::Expr(n) => node(n, lib),
        Value::List(items) => {
            format!("[{}]", items.iter().map(|i| value(i, lib, named)).collect::<Vec<_>>().join(", "))
        }
        Value::Map(m) => format!(
            "{{{}}}",
            m.iter().map(|(k, v)| format!("{}: {}", key(k), value(v, lib, named))).collect::<Vec<_>>().join(", ")
        ),
        Value::Plan(p) => plan(p, lib),
        Value::Bind(b) => match &b.transform {
            None => b.target.clone(),
            Some(expr) => format!("{} = {}", b.target, node(expr, lib)),
        },
    }
}

fn element(el: &Element, lib: &Library, named: &mut IndexMap<String, String>) -> String {
    let Some(def) = lib.component(&el.name) else {
        let args: Vec<String> = el.props.values().map(|v| value(v, lib, named)).collect();
        return format!("{}({})", el.name, args.join(", "));
    };
    let mut args: Vec<String> =
        def.params.iter().map(|p| el.props.get(&p.name).map_or("null".into(), |v| value(v, lib, named))).collect();
    while args.last().is_some_and(|a| a == "null") && !def.params[args.len() - 1].required {
        args.pop();
    }
    format!("{}({})", el.name, args.join(", "))
}

/// The tree's source, its state declarations (non-null ones) after it.
pub fn program(root: &Element, state: &Map, lib: &Library) -> String {
    let mut named = IndexMap::new();
    let text = element(root, lib, &mut named);
    let id = root.statement.clone().unwrap_or_else(|| "root".into());
    let mut lines = vec![format!("{id} = {text}")];
    lines.extend(named.into_iter().filter(|(k, _)| *k != id).map(|(_, v)| v));
    for (name, v) in state {
        if !v.is_null() {
            lines.push(format!("{name} = {}", value(v, lib, &mut IndexMap::new())));
        }
    }
    lines.join("\n")
}
