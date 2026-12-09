//! Tokens (spec §1.3). Lexing never fails: a character that matches no rule is skipped.

use crate::js;

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Newline,
    LParen,
    RParen,
    LBrack,
    RBrack,
    LBrace,
    RBrace,
    Comma,
    Colon,
    Equals,
    True,
    False,
    Null,
    Eof,
    Str(String),
    Num(f64),
    /// A lowercase or `_` identifier: a reference.
    Ident(String),
    /// An uppercase identifier: a component name, or a reference.
    Type(String),
    /// `$name`, with its `$`.
    State(String),
    /// `@name`, without its `@`.
    At(String),
    Dot,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    EqEq,
    NotEq,
    Gt,
    Lt,
    Ge,
    Le,
    And,
    Or,
    Not,
    Question,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub t: Tok,
    /// Byte offset in the source.
    pub start: usize,
}

fn word_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}

fn word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// The tokens of `src`, ending with `Eof`.
pub fn tokenize(src: &str) -> Vec<Token> {
    let b = src.as_bytes();
    let n = b.len();
    let mut out: Vec<Token> = Vec::new();
    let mut i = 0;
    let push = |out: &mut Vec<Token>, t: Tok, start: usize| out.push(Token { t, start });
    while i < n {
        while i < n && matches!(b[i], b' ' | b'\t' | b'\r') {
            i += 1;
        }
        if i >= n {
            break;
        }
        let start = i;
        let c = b[i];
        let next = b.get(i + 1).copied();
        let single = match c {
            b'\n' => Some(Tok::Newline),
            b'(' => Some(Tok::LParen),
            b')' => Some(Tok::RParen),
            b'[' => Some(Tok::LBrack),
            b']' => Some(Tok::RBrack),
            b'{' => Some(Tok::LBrace),
            b'}' => Some(Tok::RBrace),
            b',' => Some(Tok::Comma),
            b':' => Some(Tok::Colon),
            b'.' => Some(Tok::Dot),
            b'?' => Some(Tok::Question),
            b'+' => Some(Tok::Plus),
            b'*' => Some(Tok::Star),
            b'%' => Some(Tok::Percent),
            _ => None,
        };
        if let Some(t) = single {
            push(&mut out, t, start);
            i += 1;
            continue;
        }
        let pair = |one: Tok, two: Tok| if next == Some(b'=') { (two, 2) } else { (one, 1) };
        let op = match c {
            b'=' => Some(pair(Tok::Equals, Tok::EqEq)),
            b'!' => Some(pair(Tok::Not, Tok::NotEq)),
            b'>' => Some(pair(Tok::Gt, Tok::Ge)),
            b'<' => Some(pair(Tok::Lt, Tok::Le)),
            // A single `&` or `|` means `&&` or `||`.
            b'&' => Some((Tok::And, if next == Some(b'&') { 2 } else { 1 })),
            b'|' => Some((Tok::Or, if next == Some(b'|') { 2 } else { 1 })),
            _ => None,
        };
        if let Some((t, len)) = op {
            push(&mut out, t, start);
            i += len;
            continue;
        }
        if c == b'#' || (c == b'/' && next == Some(b'/')) {
            while i < n && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c == b'/' {
            push(&mut out, Tok::Slash, start);
            i += 1;
            continue;
        }
        if c == b'"' {
            i += 1;
            let mut closed = false;
            while i < n {
                if b[i] == b'\\' {
                    i += 2;
                } else if b[i] == b'"' {
                    i += 1;
                    closed = true;
                    break;
                } else {
                    i += 1;
                }
            }
            let i_end = i.min(n);
            let raw = &src[start..i_end];
            push(&mut out, Tok::Str(json_string(raw, closed)), start);
            i = i_end;
            continue;
        }
        if c == b'\'' {
            i += 1;
            let mut text = String::new();
            let mut run = i;
            while i < n {
                if b[i] == b'\\' {
                    text.push_str(&src[run..i]);
                    i += 1;
                    if i < n {
                        let ch = src[i..].chars().next().unwrap_or('\\');
                        text.push(match ch {
                            'n' => '\n',
                            't' => '\t',
                            other => other,
                        });
                        i += ch.len_utf8();
                    }
                    run = i;
                } else if b[i] == b'\'' {
                    text.push_str(&src[run..i]);
                    i += 1;
                    run = i;
                    break;
                } else {
                    i += 1;
                }
            }
            if run < i.min(n) {
                text.push_str(&src[run..i.min(n)]);
            }
            push(&mut out, Tok::Str(text), start);
            continue;
        }
        if c == b'-' {
            let after_value = out.last().is_some_and(|t| {
                matches!(
                    t.t,
                    Tok::Num(_)
                        | Tok::Str(_)
                        | Tok::Ident(_)
                        | Tok::Type(_)
                        | Tok::RParen
                        | Tok::RBrack
                        | Tok::True
                        | Tok::False
                        | Tok::Null
                        | Tok::State(_)
                        | Tok::At(_)
                )
            });
            if after_value || !next.is_some_and(|d| d.is_ascii_digit()) {
                push(&mut out, Tok::Minus, start);
                i += 1;
                continue;
            }
        }
        if c.is_ascii_digit() || c == b'-' {
            if b[i] == b'-' {
                i += 1;
            }
            while i < n && b[i].is_ascii_digit() {
                i += 1;
            }
            if i + 1 < n && b[i] == b'.' && b[i + 1].is_ascii_digit() {
                i += 1;
                while i < n && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if i < n && (b[i] == b'e' || b[i] == b'E') {
                i += 1;
                if i < n && (b[i] == b'+' || b[i] == b'-') {
                    i += 1;
                }
                while i < n && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
            push(&mut out, Tok::Num(js::string_to_number(&src[start..i])), start);
            continue;
        }
        if c == b'$' && next.is_some_and(word_start) {
            i += 1;
            while i < n && word(b[i]) {
                i += 1;
            }
            push(&mut out, Tok::State(src[start..i].to_string()), start);
            continue;
        }
        if word_start(c) {
            while i < n && word(b[i]) {
                i += 1;
            }
            let w = &src[start..i];
            let t = match w {
                "true" => Tok::True,
                "false" => Tok::False,
                "null" => Tok::Null,
                _ if c.is_ascii_uppercase() => Tok::Type(w.to_string()),
                _ => Tok::Ident(w.to_string()),
            };
            push(&mut out, t, start);
            continue;
        }
        if c == b'@' && next.is_some_and(word_start) {
            i += 1;
            let name_start = i;
            while i < n && word(b[i]) {
                i += 1;
            }
            push(&mut out, Tok::At(src[name_start..i].to_string()), start);
            continue;
        }
        // Any other character (an emoji, `;`) is skipped, whole.
        i += src[i..].chars().next().map_or(1, char::len_utf8);
    }
    out.push(Token { t: Tok::Eof, start: n });
    out
}

/// A double-quoted string's text, as `JSON.parse` reads it; when JSON refuses it (a raw control
/// character, a bad escape), the text between the quotes as written.
fn json_string(raw: &str, closed: bool) -> String {
    let inner = &raw[1..];
    let inner = if closed { &inner[..inner.len() - 1] } else { inner };
    decode_json(inner).unwrap_or_else(|| {
        // `raw.replace(/^"|"$/g, "")`: the first quote, and a last one.
        let s = &raw[1..];
        s.strip_suffix('"').unwrap_or(s).to_string()
    })
}

fn decode_json(s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    let mut pending_high: Option<u16> = None;
    while let Some(c) = chars.next() {
        if c != '\\' {
            if (c as u32) < 0x20 || c == '"' {
                return None;
            }
            if let Some(h) = pending_high.take() {
                out.push(char::from_u32(h as u32).unwrap_or('\u{FFFD}'));
            }
            out.push(c);
            continue;
        }
        let e = chars.next()?;
        let simple = match e {
            '"' => Some('"'),
            '\\' => Some('\\'),
            '/' => Some('/'),
            'b' => Some('\u{8}'),
            'f' => Some('\u{C}'),
            'n' => Some('\n'),
            'r' => Some('\r'),
            't' => Some('\t'),
            'u' => None,
            _ => return None,
        };
        if let Some(ch) = simple {
            if pending_high.take().is_some() {
                out.push('\u{FFFD}');
            }
            out.push(ch);
            continue;
        }
        let hex: String = (0..4).filter_map(|_| chars.next()).collect();
        if hex.len() != 4 {
            return None;
        }
        let unit = u16::from_str_radix(&hex, 16).ok()?;
        match (pending_high.take(), unit) {
            (Some(h), 0xDC00..=0xDFFF) => {
                let code = 0x10000 + (((h as u32) - 0xD800) << 10) + (unit as u32 - 0xDC00);
                out.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
            }
            (high, 0xD800..=0xDBFF) => {
                if high.is_some() {
                    out.push('\u{FFFD}');
                }
                pending_high = Some(unit);
            }
            (high, _) => {
                if high.is_some() {
                    out.push('\u{FFFD}');
                }
                out.push(char::from_u32(unit as u32).unwrap_or('\u{FFFD}'));
            }
        }
    }
    if pending_high.is_some() {
        out.push('\u{FFFD}');
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<Tok> {
        tokenize(src).into_iter().map(|t| t.t).collect()
    }

    #[test]
    fn minus_is_a_number_only_after_no_value() {
        assert_eq!(kinds("[1 -2]"), vec![Tok::LBrack, Tok::Num(1.0), Tok::Minus, Tok::Num(2.0), Tok::RBrack, Tok::Eof]);
        assert_eq!(kinds("[-2]"), vec![Tok::LBrack, Tok::Num(-2.0), Tok::RBrack, Tok::Eof]);
        assert_eq!(kinds("{} -2"), vec![Tok::LBrace, Tok::RBrace, Tok::Num(-2.0), Tok::Eof]);
    }

    #[test]
    fn strings_unescape() {
        assert_eq!(kinds(r#""a\nbé""#), vec![Tok::Str("a\nbé".into()), Tok::Eof]);
        assert_eq!(kinds(r"'it\'s'"), vec![Tok::Str("it's".into()), Tok::Eof]);
        assert_eq!(kinds("\"a\nb\""), vec![Tok::Str("a\nb".into()), Tok::Eof]);
        assert_eq!(kinds("a;b"), vec![Tok::Ident("a".into()), Tok::Ident("b".into()), Tok::Eof]);
    }
}
