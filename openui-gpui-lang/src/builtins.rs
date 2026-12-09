//! The built-in functions (spec §3.4), except `@Each`, which the evaluator runs.

use std::cmp::Ordering;
use std::sync::LazyLock;

use icu_collator::options::CollatorOptions;
use icu_collator::{Collator, CollatorBorrowed};

use crate::js::{self, loose_eq, to_number};
use crate::value::{Map, Value};

static COLLATOR: LazyLock<CollatorBorrowed<'static>> =
    LazyLock::new(|| Collator::try_new(Default::default(), CollatorOptions::default()).expect("root collation"));

/// Text compared as `localeCompare` does, in the root locale.
pub fn collate(a: &str, b: &str) -> Ordering {
    COLLATOR.compare(a, b)
}

fn arg<'a>(args: &'a Map, name: &str) -> &'a Value {
    args.get(name).unwrap_or(&Value::Null)
}

/// A dot path (`"customer.name"`) into a value.
fn field<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    if path.is_empty() {
        return None;
    }
    let mut cur = v;
    for part in path.split('.') {
        cur = match cur {
            Value::Map(m) => m.get(part)?,
            Value::List(items) => items.get(part.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

fn numbers(v: &Value) -> Option<&[Value]> {
    match v {
        Value::List(items) => Some(items),
        _ => None,
    }
}

/// A number, or each element of a list (nested lists too).
fn elementwise(v: &Value, f: &dyn Fn(f64) -> f64) -> Value {
    match v {
        Value::List(items) => Value::List(items.iter().map(|i| elementwise(i, f)).collect()),
        v => Value::Num(f(to_number(v))),
    }
}

fn numeric(v: &Value) -> bool {
    match v {
        Value::Num(_) => true,
        Value::Str(s) => !s.is_empty() && !js::string_to_number(s).is_nan(),
        _ => false,
    }
}

/// A stable merge sort that never panics, whatever the comparator says.
fn stable_sort(items: &mut Vec<Value>, cmp: &dyn Fn(&Value, &Value) -> f64) {
    if items.len() < 2 {
        return;
    }
    let right = items.split_off(items.len() / 2);
    let mut left = std::mem::take(items);
    let mut right = right;
    stable_sort(&mut left, cmp);
    stable_sort(&mut right, cmp);
    let (mut l, mut r) = (left.into_iter().peekable(), right.into_iter().peekable());
    while let (Some(a), Some(b)) = (l.peek(), r.peek()) {
        // Equal (or NaN) keeps the left one first.
        if cmp(a, b) > 0.0 {
            items.push(r.next().unwrap());
        } else {
            items.push(l.next().unwrap());
        }
    }
    items.extend(l);
    items.extend(r);
}

/// Runs built-in `name` on its named args; None when it is not one (or is `@Each`).
pub fn call(name: &str, args: &Map) -> Option<Value> {
    Some(match name {
        "Count" => Value::Num(numbers(arg(args, "array")).map_or(0, <[Value]>::len) as f64),
        "First" => numbers(arg(args, "array")).and_then(|a| a.first()).cloned().unwrap_or(Value::Null),
        "Last" => numbers(arg(args, "array")).and_then(|a| a.last()).cloned().unwrap_or(Value::Null),
        "Sum" => Value::Num(numbers(arg(args, "numbers")).map_or(0.0, |a| a.iter().map(to_number).sum())),
        "Avg" => Value::Num(match numbers(arg(args, "numbers")) {
            Some(a) if !a.is_empty() => a.iter().map(to_number).sum::<f64>() / a.len() as f64,
            _ => 0.0,
        }),
        "Min" | "Max" => Value::Num(match numbers(arg(args, "numbers")) {
            Some(a) if !a.is_empty() => {
                let pick = |x: f64, y: f64| {
                    // Math.min/max: NaN wins; -0 below 0.
                    if x.is_nan() || y.is_nan() {
                        f64::NAN
                    } else if name == "Min" {
                        if y < x { y } else { x }
                    } else if y > x {
                        y
                    } else {
                        x
                    }
                };
                a.iter().map(to_number).fold(to_number(&a[0]), pick)
            }
            _ => 0.0,
        }),
        "Sort" => {
            let array = arg(args, "array");
            let Value::List(items) = array else { return Some(array.clone()) };
            let f = match arg(args, "field") {
                Value::Null => String::new(),
                v => js::to_string(v),
            };
            let desc = match arg(args, "direction") {
                Value::Null => false,
                v => js::to_string(v) == "desc",
            };
            let key = |v: &Value| -> Value {
                if f.is_empty() { v.clone() } else { field(v, &f).cloned().unwrap_or(Value::Null) }
            };
            let cmp = |a: &Value, b: &Value| -> f64 {
                let (av, bv) = (key(a), key(b));
                let order = if numeric(&av) && numeric(&bv) {
                    let d = to_number(&av) - to_number(&bv);
                    if d.is_nan() { 0.0 } else { d }
                } else {
                    let text = |v: &Value| if v.is_null() { String::new() } else { js::to_string(v) };
                    collate(&text(&av), &text(&bv)) as i8 as f64
                };
                if desc { -order } else { order }
            };
            let mut items = items.clone();
            stable_sort(&mut items, &cmp);
            Value::List(items)
        }
        "Filter" => {
            let Value::List(items) = arg(args, "array") else { return Some(Value::List(Vec::new())) };
            let f = match arg(args, "field") {
                Value::Null => String::new(),
                v => js::to_string(v),
            };
            let op = match arg(args, "operator") {
                Value::Null => "==".to_string(),
                v => js::to_string(v),
            };
            let value = arg(args, "value");
            let keep = |item: &Value| -> bool {
                let v = if f.is_empty() { item.clone() } else { field(item, &f).cloned().unwrap_or(Value::Null) };
                match op.as_str() {
                    "==" => loose_eq(&v, value),
                    "!=" => !loose_eq(&v, value),
                    ">" => to_number(&v) > to_number(value),
                    "<" => to_number(&v) < to_number(value),
                    ">=" => to_number(&v) >= to_number(value),
                    "<=" => to_number(&v) <= to_number(value),
                    "contains" => {
                        let text = |v: &Value| if v.is_null() { String::new() } else { js::to_string(v) };
                        text(&v).contains(&text(value))
                    }
                    _ => false,
                }
            };
            Value::List(items.iter().filter(|i| keep(i)).cloned().collect())
        }
        "Round" => {
            let d = match arg(args, "decimals") {
                Value::Null => 0.0,
                v => to_number(v),
            };
            let factor = 10f64.powf(d);
            elementwise(arg(args, "number"), &|n| js::round(n * factor) / factor)
        }
        "Abs" => elementwise(arg(args, "number"), &f64::abs),
        "Floor" => elementwise(arg(args, "number"), &f64::floor),
        "Ceil" => elementwise(arg(args, "number"), &f64::ceil),
        _ => return None,
    })
}
