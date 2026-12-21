//! An input's validation rules (spec §5.4): `{ required: true, email: true, maxLength: 80 }`.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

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

fn rule_bound(arg: Option<&Value>) -> f64 {
    match arg {
        Some(Value::Num(n)) => *n,
        Some(Value::Str(s)) => js::string_to_number(s),
        Some(Value::Bool(b)) => *b as u8 as f64,
        _ => f64::NAN,
    }
}

/// A `pattern` rule compiled: by `regex` when it can, else by `fancy_regex` for what JavaScript
/// takes and `regex` doesn't (lookaround, backreferences).
enum Pattern {
    Plain(Regex),
    Fancy(fancy_regex::Regex),
}

/// Patterns compiled so far, by their text (`None` for one that doesn't compile). A control
/// checks its rules on every draw, and compiling a pattern costs far more than the check
/// (~190 µs for a lookahead), so each is compiled once. Patterns come from replies, a handful
/// per form; the cap only bounds a long session.
static PATTERNS: LazyLock<Mutex<HashMap<String, Option<Pattern>>>> = LazyLock::new(Mutex::default);
const MAX_PATTERNS: usize = 256;

fn pattern_matches(pattern: &str, text: &str) -> Option<bool> {
    let mut patterns = PATTERNS.lock().unwrap_or_else(|e| e.into_inner());
    if !patterns.contains_key(pattern) {
        if patterns.len() >= MAX_PATTERNS {
            patterns.clear();
        }
        let compiled = match Regex::new(pattern) {
            Ok(re) => Some(Pattern::Plain(re)),
            Err(_) => fancy_regex::Regex::new(pattern).ok().map(Pattern::Fancy),
        };
        patterns.insert(pattern.to_string(), compiled);
    }
    match patterns.get(pattern)?.as_ref()? {
        Pattern::Plain(re) => Some(re.is_match(text)),
        Pattern::Fancy(re) => re.is_match(text).ok(),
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
                let bound = rule_bound(rule.arg.as_ref());
                if n.is_nan() || bound.is_nan() {
                    None
                } else if rule.kind == "min" && n < bound {
                    Some(format!("Must be at least {}", js::number_to_string(bound)))
                } else if rule.kind == "max" && n > bound {
                    Some(format!("Must be no more than {}", js::number_to_string(bound)))
                } else {
                    None
                }
            }
            "minLength" | "maxLength" => match value {
                Value::Str(s) => {
                    let len = js::utf16_len(s) as f64;
                    let bound = rule_bound(rule.arg.as_ref());
                    if bound.is_nan() {
                        None
                    } else if rule.kind == "minLength" && len < bound {
                        Some(format!("Must be at least {} characters", js::number_to_string(bound)))
                    } else if rule.kind == "maxLength" && len > bound {
                        Some(format!("Must be no more than {} characters", js::number_to_string(bound)))
                    } else {
                        None
                    }
                }
                _ => None,
            },
            "pattern" => match (value, &rule.arg) {
                (Value::Str(s), Some(Value::Str(p))) => match pattern_matches(p, s) {
                    Some(false) => Some("Invalid format".into()),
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{check, parse};
    use crate::value::Value;

    fn rules(j: serde_json::Value) -> Vec<super::Rule> {
        parse(&Value::from_json(&j))
    }

    fn fails(value: Value, j: serde_json::Value) -> bool {
        check(&value, &rules(j)).is_some()
    }

    #[test]
    fn required_fails_only_an_empty_list() {
        let list = |j: serde_json::Value| Value::from_json(&j);
        assert!(fails(list(json!([])), json!({ "required": true })));
        assert!(!fails(list(json!([null, "x"])), json!({ "required": true })));
        assert!(!fails(list(json!(["chip1", "chip2"])), json!({ "required": true })));
    }

    #[test]
    fn bounds_read_numeric_strings_and_skip_the_rest() {
        // JS's Number("abc") is NaN, which no value fails.
        let bad = json!({ "min": "abc", "max": "xyz", "minLength": "nope", "maxLength": "nope" });
        assert!(!fails(Value::Num(-5.0), bad.clone()));
        assert!(!fails(Value::Str("hi".into()), bad));
        let good = json!({ "min": "10", "maxLength": "3" });
        assert!(fails(Value::Num(5.0), good.clone()));
        assert!(fails(Value::Str("abcd".into()), good));
    }

    #[test]
    fn patterns_take_js_lookaround_and_backreferences() {
        let strong = json!({ "pattern": "^(?=.*[A-Z])(?=.*\\d).{8,}$" });
        assert!(!fails(Value::Str("Abcdef12".into()), strong.clone()));
        assert!(fails(Value::Str("abcdef12".into()), strong.clone()));
        assert!(fails(Value::Str("ABCDEFGH".into()), strong));
        let repeated = json!({ "pattern": "^(\\w+)-\\1$" });
        assert!(!fails(Value::Str("foo-foo".into()), repeated.clone()));
        assert!(fails(Value::Str("foo-bar".into()), repeated));
        // A pattern that doesn't compile is skipped.
        assert!(!fails(Value::Str("anything".into()), json!({ "pattern": "[unclosed" })));
    }
}
