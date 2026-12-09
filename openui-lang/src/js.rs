//! The JavaScript rules the language keeps (spec §3.1): ToNumber on strings, loose equality,
//! Number::toString, `String()`, truthiness, `Math.round`, `parseFloat`, and JS's whitespace.
//! Clients in other languages must reproduce them, so every client and the reference renderer
//! agree on every value.

use crate::value::Value;

/// JS WhiteSpace and LineTerminator (what `String.prototype.trim` and `Number()` skip).
pub fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}'
    )
}

/// `String.prototype.trim`.
pub fn trim(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// `String.prototype.trimEnd`.
pub fn trim_end(s: &str) -> &str {
    s.trim_end_matches(is_space)
}

/// ECMA-262 StringToNumber (`Number("…")`): NaN when the text is not a number.
pub fn string_to_number(s: &str) -> f64 {
    let t = trim(s);
    if t.is_empty() {
        return 0.0;
    }
    match t {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    let b = t.as_bytes();
    if b.len() > 2 && b[0] == b'0' {
        let radix = match b[1] {
            b'x' | b'X' => 16,
            b'o' | b'O' => 8,
            b'b' | b'B' => 2,
            _ => 0,
        };
        if radix != 0 {
            let mut n = 0f64;
            for &c in &b[2..] {
                match (c as char).to_digit(radix) {
                    Some(d) => n = n * radix as f64 + d as f64,
                    None => return f64::NAN,
                }
            }
            return n;
        }
    }
    if !decimal_literal(b) {
        return f64::NAN;
    }
    t.parse::<f64>().unwrap_or(f64::NAN)
}

/// StrDecimalLiteral: `[+-]? (digits [. digits?] | . digits) ([eE] [+-]? digits)?`, the whole text.
fn decimal_literal(b: &[u8]) -> bool {
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let whole = digits(b, &mut i);
    let mut fraction = 0;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        fraction = digits(b, &mut i);
    }
    if whole == 0 && fraction == 0 {
        return false;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        if digits(b, &mut i) == 0 {
            return false;
        }
    }
    i == b.len()
}

fn digits(b: &[u8], i: &mut usize) -> usize {
    let start = *i;
    while *i < b.len() && b[*i].is_ascii_digit() {
        *i += 1;
    }
    *i - start
}

/// `parseFloat`: the longest decimal prefix after leading whitespace, else NaN.
pub fn parse_float(s: &str) -> f64 {
    let t = s.trim_start_matches(is_space);
    for word in ["Infinity", "+Infinity"] {
        if t.starts_with(word) {
            return f64::INFINITY;
        }
    }
    if t.starts_with("-Infinity") {
        return f64::NEG_INFINITY;
    }
    let b = t.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let whole = digits(b, &mut i);
    let mut end = i;
    let mut fraction = 0;
    if i < b.len() && b[i] == b'.' {
        let mut j = i + 1;
        fraction = digits(b, &mut j);
        if whole > 0 || fraction > 0 {
            end = j;
            i = j;
        }
    }
    if whole == 0 && fraction == 0 {
        return f64::NAN;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        if digits(b, &mut j) > 0 {
            end = j;
        }
    }
    let text = t[..end].trim_end_matches('.');
    text.parse::<f64>().unwrap_or(f64::NAN)
}

/// Number::toString(10): shortest digits that read back the same, laid out as JS does.
pub fn number_to_string(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x == 0.0 {
        return "0".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    let sign = if x < 0.0 { "-" } else { "" };
    // `{:e}` writes the shortest round-trip digits: "1.2345e3", "5e-7".
    let sci = format!("{:e}", x.abs());
    let (mantissa, exponent) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i32;
    let n = exponent + 1;
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let e = n - 1;
        let sign = if e >= 0 { "+" } else { "-" };
        if k == 1 {
            format!("{digits}e{sign}{}", e.abs())
        } else {
            format!("{}.{}e{sign}{}", &digits[..1], &digits[1..], e.abs())
        }
    };
    format!("{sign}{body}")
}

/// The spec's `toNumber` (§3.1): a number is itself, a string parses or is 0 (NaN never
/// appears), `true` is 1, everything else 0.
pub fn to_number(v: &Value) -> f64 {
    match v {
        Value::Num(n) => *n,
        Value::Str(s) => {
            let n = string_to_number(s);
            if n.is_nan() { 0.0 } else { n }
        }
        Value::Bool(b) => *b as u8 as f64,
        _ => 0.0,
    }
}

/// `String(v)`: null is "null"; a list joins its elements with commas (null as ""). A pending
/// value (not arrived yet) is "".
pub fn to_string(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Pending => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Num(n) => number_to_string(*n),
        Value::Str(s) => s.clone(),
        Value::List(items) => items
            .iter()
            .map(|item| match item {
                Value::Null | Value::Pending => String::new(),
                item => to_string(item),
            })
            .collect::<Vec<_>>()
            .join(","),
        _ => "[object Object]".into(),
    }
}

/// ToBoolean.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Num(n) => *n != 0.0 && !n.is_nan(),
        Value::Str(s) => !s.is_empty(),
        _ => true,
    }
}

/// IsLooselyEqual (`==`). Two lists or objects are never equal: JS compares them by identity,
/// and a value here has none.
pub fn loose_eq(a: &Value, b: &Value) -> bool {
    use Value::*;
    match (a, b) {
        (Null, Null) => true,
        (Null, _) | (_, Null) => false,
        (Num(x), Num(y)) => x == y,
        (Str(x), Str(y)) => x == y,
        (Bool(x), Bool(y)) => x == y,
        (Num(x), Str(s)) | (Str(s), Num(x)) => *x == string_to_number(s),
        (Bool(x), other) | (other, Bool(x)) => loose_eq(&Num(*x as u8 as f64), other),
        (Num(_) | Str(_), object) | (object, Num(_) | Str(_)) => {
            let primitive = Str(to_string(object));
            let other = if matches!(a, Num(_) | Str(_)) { a } else { b };
            loose_eq(&primitive, other)
        }
        _ => false,
    }
}

/// `Math.round`: halves toward +∞.
pub fn round(x: f64) -> f64 {
    if !x.is_finite() || x == 0.0 {
        return x;
    }
    let floor = x.floor();
    if x - floor >= 0.5 { floor + 1.0 } else { floor }
}

/// A string's `.length`: UTF-16 code units.
pub fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `s[i]` on a string: the UTF-16 unit at `i` as text (a lone surrogate reads as U+FFFD).
pub fn utf16_at(s: &str, i: usize) -> Option<String> {
    let unit = s.encode_utf16().nth(i)?;
    Some(char::decode_utf16([unit]).map(|c| c.unwrap_or('\u{FFFD}')).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_as_js_reads_them() {
        assert_eq!(string_to_number(" 12 "), 12.0);
        assert_eq!(string_to_number(""), 0.0);
        assert_eq!(string_to_number("0x1F"), 31.0);
        assert_eq!(string_to_number("1e3"), 1000.0);
        assert_eq!(string_to_number(".5"), 0.5);
        assert_eq!(string_to_number("5."), 5.0);
        assert!(string_to_number("inf").is_nan());
        assert!(string_to_number("nan").is_nan());
        assert!(string_to_number("12abc").is_nan());
        assert!(string_to_number("1e").is_nan());
        assert_eq!(string_to_number("-Infinity"), f64::NEG_INFINITY);
        assert_eq!(parse_float("12abc"), 12.0);
        assert_eq!(parse_float("  -3.5e2x"), -350.0);
        assert!(parse_float("abc").is_nan());
    }

    #[test]
    fn numbers_write_as_js_writes_them() {
        for (n, s) in [
            (1.0, "1"),
            (-0.0, "0"),
            (0.1 + 0.2, "0.30000000000000004"),
            (1e21, "1e+21"),
            (1e20, "100000000000000000000"),
            (1.5e-7, "1.5e-7"),
            (0.000001, "0.000001"),
            (123.456, "123.456"),
            (-42.0, "-42"),
        ] {
            assert_eq!(number_to_string(n), s);
        }
    }

    #[test]
    fn equality_is_loose() {
        assert!(loose_eq(&Value::Num(5.0), &Value::Str("5".into())));
        assert!(loose_eq(&Value::Bool(true), &Value::Num(1.0)));
        assert!(!loose_eq(&Value::Null, &Value::Num(0.0)));
        assert!(loose_eq(&Value::List(vec![Value::Num(1.0), Value::Num(2.0)]), &Value::Str("1,2".into())));
        assert_eq!(round(0.49999999999999994), 0.0);
        assert_eq!(round(-2.5), -2.0);
        assert_eq!(round(2.5), 3.0);
    }
}
