//! An input's validation rules (spec §5.4): `{ required: true, email: true, maxLength: 80 }`.

use std::sync::LazyLock;

use regex::Regex;

use crate::js;
use crate::value::Value;

static EMAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[^\s@]+@[^\s@]+\.[^\s@]+$").unwrap());

/// One rule and its argument.
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub kind: String,
    pub arg: Option<Value>,
}

/// The rules in a rules object, in order; false or null ones skipped.
pub fn parse(rules: &Value) -> Vec<Rule> {
    let Value::Map(m) = rules else { return Vec::new() };
    m.iter()
        .filter(|(_, v)| !matches!(v, Value::Bool(false) | Value::Null))
        .map(|(k, v)| Rule { kind: k.clone(), arg: (!matches!(v, Value::Bool(true))).then(|| v.clone()) })
        .collect()
}

fn empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Str(s) => s.is_empty(),
        Value::List(l) => l.is_empty(),
        Value::Map(m) => match m.get("value") {
            Some(inner) => empty(inner),
            None => m.is_empty(),
        },
        _ => false,
    }
}

fn number_of(v: &Value) -> f64 {
    match v {
        Value::Num(n) => *n,
        v => js::parse_float(&js::to_string(v)),
    }
}

/// The first failing rule's message, or None when `value` passes.
pub fn check(value: &Value, rules: &[Rule]) -> Option<String> {
    for rule in rules {
        let arg = rule.arg.as_ref().map(js::to_number);
        let error: Option<String> = match rule.kind.as_str() {
            "required" => {
                if empty(value) {
                    Some("This field is required".into())
                } else if let Value::Map(m) = value
                    && !m.is_empty()
                    && m.values().all(|v| matches!(v, Value::Bool(_)))
                    && !m.values().any(|v| matches!(v, Value::Bool(true)))
                {
                    Some("At least one option is required".into())
                } else {
                    None
                }
            }
            _ if empty(value) => None,
            "email" => match value {
                Value::Str(s) if EMAIL.is_match(s) => None,
                _ => Some("Please enter a valid email".into()),
            },
            "url" => match value {
                Value::Str(s) if url::Url::parse(s).is_ok() => None,
                _ => Some("Please enter a valid URL".into()),
            },
            "numeric" => match value {
                Value::Num(n) if !n.is_nan() => None,
                Value::Str(s) if !js::parse_float(s).is_nan() && !js::trim(s).is_empty() => None,
                _ => Some("Must be a number".into()),
            },
            "min" | "max" => {
                let n = number_of(value);
                let bound = arg.unwrap_or(f64::NAN);
                if n.is_nan() {
                    None
                } else if rule.kind == "min" && n.partial_cmp(&bound).is_none_or(|o| o.is_lt()) {
                    Some(format!("Must be at least {}", js::number_to_string(bound)))
                } else if rule.kind == "max" && n.partial_cmp(&bound).is_none_or(|o| o.is_gt()) {
                    Some(format!("Must be no more than {}", js::number_to_string(bound)))
                } else {
                    None
                }
            }
            "minLength" | "maxLength" => match value {
                Value::Str(s) => {
                    let len = js::utf16_len(s) as f64;
                    let bound = arg.unwrap_or(f64::NAN);
                    if rule.kind == "minLength" && len.partial_cmp(&bound).is_none_or(|o| o.is_lt()) {
                        Some(format!("Must be at least {} characters", js::number_to_string(bound)))
                    } else if rule.kind == "maxLength" && len.partial_cmp(&bound).is_none_or(|o| o.is_gt()) {
                        Some(format!("Must be no more than {} characters", js::number_to_string(bound)))
                    } else {
                        None
                    }
                }
                _ => None,
            },
            "pattern" => match (value, &rule.arg) {
                (Value::Str(s), Some(Value::Str(p))) => match Regex::new(p) {
                    Ok(re) if !re.is_match(s) => Some("Invalid format".into()),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        };
        if error.is_some() {
            return error;
        }
    }
    None
}
