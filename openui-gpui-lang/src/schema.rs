//! Checking values against a param's JSON Schema (spec §8.2, §8.4), with the edge rule: a
//! schema default steps in, an optional prop or a list item is left out, a required one makes
//! its parent invalid.

use serde_json::Value as J;

use crate::library::{Library, Param, default_of};
use crate::problem::{Problem, Source};
use crate::value::Value;

/// What checking a value gave.
#[derive(Clone, Debug, PartialEq)]
pub enum Checked {
    Same,
    Changed(Value),
    Invalid,
}

/// What stands in for an invalid value.
pub enum Resolved {
    Value(Value),
    Invalid,
    Omit,
}

/// The default, else invalid when required, else left out.
pub fn resolve_invalid(required: bool, default: Option<Value>) -> Resolved {
    match default {
        Some(v) => Resolved::Value(v),
        None if required => Resolved::Invalid,
        None => Resolved::Omit,
    }
}

/// A problem being reported: what, and where.
pub enum Issue {
    TypeMismatch { expected: String, actual: String },
    MissingRequired { signature: Option<String> },
    NullRequired { signature: Option<String> },
    UnknownComponent { available: Vec<String> },
    InlineReserved,
    ExcessArgs { declared: usize, got: usize },
    UnknownFunction,
    QueryCycle { cycle: Vec<String> },
    NoRoot { reason: NoRoot },
    NotAllowed { hint: String },
    UnknownTool { tools: Vec<String> },
    TooDeep,
    TooLarge,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NoRoot {
    Missing,
    NotComponent,
    Fallback,
}

/// Collects problems, each naming the statement being worked on.
#[derive(Default)]
pub struct Report {
    pub errors: Vec<Problem>,
    pub current: Option<String>,
    /// The statement being checked may still grow: enum checks and required keys wait.
    pub partial: bool,
}

impl Report {
    pub fn push(&mut self, component: &str, path: &str, issue: Issue) {
        let (code, message, hint) = describe(component, path, &issue);
        let mut p = Problem::new(Source::Parser, code, message);
        p.statement_id = self.current.clone();
        p.component = Some(component.to_string());
        p.path = (!path.is_empty()).then(|| path.to_string());
        p.hint = hint;
        p.warning = matches!(issue, Issue::NoRoot { reason: NoRoot::Fallback });
        self.errors.push(p);
    }
}

fn describe(component: &str, path: &str, issue: &Issue) -> (&'static str, String, Option<String>) {
    match issue {
        Issue::TypeMismatch { expected, actual } => {
            ("type-mismatch", format!("field \"{path}\" expects {expected} but got {actual}"), None)
        }
        Issue::MissingRequired { signature } => {
            ("missing-required", format!("missing required field \"{path}\""), signature.clone())
        }
        Issue::NullRequired { signature } => {
            ("null-required", format!("required field \"{path}\" cannot be null"), signature.clone())
        }
        Issue::UnknownComponent { available } => (
            "unknown-component",
            format!("Unknown component \"{component}\": not in the library"),
            (!available.is_empty()).then(|| format!("Available components: {}", available.join(", "))),
        ),
        Issue::InlineReserved => (
            "inline-reserved",
            format!("{component}() must be a statement of its own (name = {component}(…)), not used inline as a value"),
            None,
        ),
        Issue::ExcessArgs { declared, got } => (
            "excess-args",
            format!("{component} takes {declared} arg(s), got {got} ({} excess dropped)", got - declared),
            None,
        ),
        Issue::UnknownFunction => (
            "unknown-function",
            format!("Unknown function \"@{component}\": not a built-in or action. The call evaluates to null"),
            None,
        ),
        Issue::QueryCycle { cycle } => (
            "query-cycle",
            format!(
                "Queries {} read each other's results, so none of them can run first. They do not run",
                cycle.join(", ")
            ),
            None,
        ),
        Issue::NoRoot { reason } => (
            "no-root",
            match reason {
                NoRoot::NotComponent => "root does not evaluate to a component".into(),
                NoRoot::Fallback => format!(
                    "No root statement. Rendering the first statement that calls the root component {component}"
                ),
                NoRoot::Missing if component.is_empty() => "No root statement".into(),
                NoRoot::Missing => format!("No root statement, and no statement calls the root component {component}"),
            },
            Some("Start the program with root = …".into()),
        ),
        Issue::NotAllowed { hint } => ("not-allowed", format!("{component} is not allowed here"), Some(hint.clone())),
        Issue::TooDeep => (
            "too-deep",
            "Nested too deeply; the rest of it is left out".into(),
            Some("Name parts as their own statements and keep nesting shallow".into()),
        ),
        Issue::TooLarge => (
            "too-large",
            "The page grew too large to build; the rest is left out".into(),
            Some("Use fewer repeated references and smaller lists".into()),
        ),
        Issue::UnknownTool { tools } => {
            ("unknown-tool", format!("Unknown data tool \"{component}\""), Some(format!("Tools: {}", tools.join(", "))))
        }
    }
}

/// `Name(a*: string, b: "x"|"y")`: required params starred, in positional order.
pub fn signature(name: &str, params: &[Param]) -> String {
    let rendered: Vec<String> = params
        .iter()
        .map(|p| {
            let marked = if p.required { format!("{}*", p.name) } else { p.name.clone() };
            match p.schema.as_ref().and_then(type_name) {
                Some(t) => format!("{marked}: {t}"),
                None => marked,
            }
        })
        .collect();
    format!("{name}({})", rendered.join(", "))
}

fn ref_name(s: &serde_json::Map<String, J>) -> Option<&str> {
    s.get("$ref").and_then(J::as_str).and_then(|r| r.rsplit('/').next())
}

/// A param's type, for signatures and hints.
pub fn type_name(schema: &J) -> Option<String> {
    let s = schema.as_object()?;
    if let Some(r) = ref_name(s) {
        return Some(r.to_string());
    }
    if let Some(values) = enum_values(s) {
        return Some(values.iter().map(|v| v.to_string()).collect::<Vec<_>>().join("|"));
    }
    if let Some(t) = scalar_type(s) {
        return Some(t.to_string());
    }
    s.get("type").and_then(J::as_str).map(str::to_string)
}

fn enum_values(s: &serde_json::Map<String, J>) -> Option<&[J]> {
    if let Some(e) = s.get("enum").and_then(J::as_array) {
        return Some(e);
    }
    s.get("const").map(std::slice::from_ref)
}

fn scalar_type(s: &serde_json::Map<String, J>) -> Option<&'static str> {
    match s.get("type").and_then(J::as_str) {
        Some("string") => Some("string"),
        Some("number" | "integer") => Some("number"),
        Some("boolean") => Some("boolean"),
        _ => None,
    }
}

fn composite(s: &serde_json::Map<String, J>) -> bool {
    // One pass over a schema's few keys, rather than four lookups.
    s.keys().any(|k| matches!(k.as_str(), "$ref" | "anyOf" | "oneOf" | "allOf"))
}

/// JS `typeof`.
fn type_of(v: &Value) -> &'static str {
    match v {
        Value::Str(_) => "string",
        Value::Num(_) => "number",
        Value::Bool(_) => "boolean",
        Value::Null => "object",
        _ => "object",
    }
}

/// `typeof`, with lists as "array".
fn js_type(v: &Value) -> &'static str {
    match v {
        Value::List(_) => "array",
        v => type_of(v),
    }
}

/// SameValueZero against a schema literal.
fn same_value(v: &Value, j: &J) -> bool {
    match (v, j) {
        (Value::Str(a), J::String(b)) => a == b,
        (Value::Bool(a), J::Bool(b)) => a == b,
        (Value::Num(a), J::Number(b)) => b.as_f64().is_some_and(|b| *a == b),
        _ => false,
    }
}

fn slot_refs(s: &serde_json::Map<String, J>) -> Vec<Option<String>> {
    match s.get("anyOf").or_else(|| s.get("oneOf")).and_then(J::as_array) {
        Some(options) => options.iter().map(|o| o.as_object().and_then(ref_name).map(str::to_string)).collect(),
        None => vec![ref_name(s).map(str::to_string)],
    }
}

/// Checks `value` against `schema`, reporting every violation.
pub fn check(value: &Value, schema: &J, component: &str, path: &str, lib: &Library, report: &mut Report) -> Checked {
    let Some(s) = schema.as_object() else { return Checked::Same };
    match value {
        // A pending value is checked once it arrives.
        Value::Null | Value::Expr(_) | Value::Pending => return Checked::Same,
        Value::Element(el) => {
            // Only a component's position is checked here; its own args are checked apart.
            if composite(s) {
                return Checked::Same;
            }
            if s.get("type").is_some_and(J::is_string) || s.contains_key("enum") || s.contains_key("const") {
                let expected = s.get("type").and_then(J::as_str).unwrap_or("a literal value").to_string();
                report.push(
                    component,
                    path,
                    Issue::TypeMismatch { expected, actual: format!("component \"{}\"", el.name) },
                );
                return Checked::Invalid;
            }
            return Checked::Same;
        }
        _ => {}
    }
    if composite(s) {
        let refs = slot_refs(s);
        let only_components =
            !refs.is_empty() && refs.iter().all(|r| r.as_ref().is_some_and(|n| lib.components.contains_key(n)));
        if !only_components {
            return Checked::Same;
        }
        let actual = match value {
            Value::List(_) => "array",
            Value::Map(_) => "plain object",
            v => type_of(v),
        };
        let expected = refs.into_iter().flatten().collect::<Vec<_>>().join(" | ");
        report.push(component, path, Issue::TypeMismatch { expected, actual: actual.into() });
        return Checked::Invalid;
    }
    match s.get("type").and_then(J::as_str) {
        Some("object") => check_object(value, s, component, path, lib, report),
        Some("array") => check_list(value, s, component, path, lib, report),
        _ => check_leaf(value, s, component, path, report),
    }
}

fn check_object(
    value: &Value,
    s: &serde_json::Map<String, J>,
    component: &str,
    path: &str,
    lib: &Library,
    report: &mut Report,
) -> Checked {
    let obj = match value {
        Value::Map(m) => m,
        Value::Plan(_) | Value::Bind(_) | Value::Assign { .. } => return Checked::Same,
        v => {
            report.push(component, path, Issue::TypeMismatch { expected: "object".into(), actual: js_type(v).into() });
            return Checked::Invalid;
        }
    };
    let empty = serde_json::Map::new();
    let props = s.get("properties").and_then(J::as_object).unwrap_or(&empty);
    let required: Vec<&str> =
        s.get("required").and_then(J::as_array).map(|r| r.iter().filter_map(J::as_str).collect()).unwrap_or_default();
    let mut out: Option<crate::value::Map> = None;
    let mut invalid = false;
    if !report.partial {
        for key in &required {
            let present = obj.get(*key);
            if present.is_none_or(Value::is_null) {
                if let Some(fallback) = props.get(*key).and_then(default_of) {
                    out.get_or_insert_with(|| obj.clone()).insert(key.to_string(), fallback);
                    continue;
                }
                let issue = if present.is_some() {
                    Issue::NullRequired { signature: None }
                } else {
                    Issue::MissingRequired { signature: None }
                };
                report.push(component, &format!("{path}/{key}"), issue);
                invalid = true;
            }
        }
    }
    for (key, sub) in props {
        let Some(item) = obj.get(key) else { continue };
        let next = match check(item, sub, component, &format!("{path}/{key}"), lib, report) {
            Checked::Same => continue,
            Checked::Changed(v) => Some(v),
            Checked::Invalid => match resolve_invalid(required.contains(&key.as_str()), default_of(sub)) {
                Resolved::Invalid => {
                    invalid = true;
                    continue;
                }
                Resolved::Omit => None,
                Resolved::Value(v) => Some(v),
            },
        };
        let out = out.get_or_insert_with(|| obj.clone());
        match next {
            Some(v) => {
                out.insert(key.clone(), v);
            }
            None => {
                out.shift_remove(key);
            }
        }
    }
    if invalid { Checked::Invalid } else { out.map_or(Checked::Same, |o| Checked::Changed(Value::Map(o))) }
}

fn check_list(
    value: &Value,
    s: &serde_json::Map<String, J>,
    component: &str,
    path: &str,
    lib: &Library,
    report: &mut Report,
) -> Checked {
    let Value::List(items) = value else {
        report.push(component, path, Issue::TypeMismatch { expected: "array".into(), actual: js_type(value).into() });
        return Checked::Invalid;
    };
    let Some(schema) = s.get("items").filter(|i| i.is_object()) else { return Checked::Same };
    let mut out: Option<Vec<Value>> = None;
    for (i, item) in items.iter().enumerate() {
        let next = check(item, schema, component, &format!("{path}/{i}"), lib, report);
        if next != Checked::Same && out.is_none() {
            out = Some(items[..i].to_vec());
        }
        if let Some(out) = &mut out {
            match next {
                Checked::Same => out.push(item.clone()),
                Checked::Changed(v) => out.push(v),
                Checked::Invalid => {}
            }
        }
    }
    out.map_or(Checked::Same, |o| Checked::Changed(Value::List(o)))
}

fn check_leaf(
    value: &Value,
    s: &serde_json::Map<String, J>,
    component: &str,
    path: &str,
    report: &mut Report,
) -> Checked {
    let values = enum_values(s);
    let scalar = scalar_type(s);
    if values.is_none() && scalar.is_none() {
        return Checked::Same;
    }
    let actual = type_of(value);
    let mismatch = if let Some(values) = values {
        // An enum in an open statement waits: a partial literal may still grow into a member.
        if report.partial || !matches!(value, Value::Str(_) | Value::Num(_) | Value::Bool(_)) {
            return Checked::Same;
        }
        if values.iter().any(|v| same_value(value, v)) {
            return Checked::Same;
        }
        let expected = values.iter().map(J::to_string).collect::<Vec<_>>().join(", ");
        (format!("one of [{expected}]"), value.to_json().to_string())
    } else {
        let expected = scalar.unwrap_or("");
        if expected == actual {
            return Checked::Same;
        }
        (expected.to_string(), js_type(value).to_string())
    };
    report.push(component, path, Issue::TypeMismatch { expected: mismatch.0, actual: mismatch.1 });
    Checked::Invalid
}
