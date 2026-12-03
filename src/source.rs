//! Preparing source text (spec §1.2): the program out of markdown fences, comments stripped,
//! trimmed; and closing what a streaming text left open (§4, rule 2).

use std::sync::LazyLock;

use regex::Regex;

use crate::js;

/// A line that starts with ```, then an optional tag and the rest of the line.
static FENCE_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[ \t]*```[ \t]*([A-Za-z0-9_.+-]*)[ \t]*(.*?)[ \t]*\r?$").unwrap());
static STATEMENT_HEAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*\$?[A-Za-z_][A-Za-z0-9_]*\s*=").unwrap());
static LEADING_COMMENTS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\s*(//|#)[^\n]*\n)+").unwrap());

/// Text that starts a statement: `name =` or `$name =` (not `==`).
pub fn starts_statement(text: &str) -> bool {
    STATEMENT_HEAD.find(text).is_some_and(|m| !text[m.end()..].starts_with('='))
}

/// Code on a fence opener's line (```openui root = … or ```root = …).
fn opener_code(tag: &str, rest: &str) -> Option<String> {
    if starts_statement(rest) {
        return Some(rest.to_string());
    }
    if !tag.is_empty() && rest.starts_with('=') && !rest.starts_with("==") {
        return Some(format!("{tag} {rest}"));
    }
    None
}

struct Scan {
    open: bool,
    depth: usize,
}

/// A line of code's effect on an open `"…"` string and the bracket depth.
fn scan_code(line: &str, state: &mut Scan) {
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if state.open {
            if c == b'\\' {
                i += 1;
            } else if c == b'"' {
                state.open = false;
            }
        } else if c == b'"' {
            state.open = true;
        } else if matches!(c, b'(' | b'[' | b'{') {
            state.depth += 1;
        } else if matches!(c, b')' | b']' | b'}') && state.depth > 0 {
            state.depth -= 1;
        }
        i += 1;
    }
}

fn starts_program(block: &str) -> bool {
    starts_statement(&LEADING_COMMENTS.replace(block, ""))
}

/// The program out of markdown code fences, or the input when no fence holds one.
pub fn strip_fences(input: &str) -> String {
    if !input.contains("```") {
        return input.to_string();
    }
    let mut blocks: Vec<String> = Vec::new();
    let mut outside: Vec<&str> = Vec::new();
    let mut body: Option<Vec<String>> = None;
    let mut script = false;
    let mut scan = Scan { open: false, depth: 0 };
    for line in input.split('\n') {
        let fence = if scan.open { None } else { FENCE_LINE.captures(line) };
        let Some(fence) = fence else {
            if script {
                continue;
            }
            match &mut body {
                Some(body) => body.push(line.to_string()),
                None => outside.push(line),
            }
            if scan.open || scan.depth > 0 || body.is_some() || starts_statement(line) {
                scan_code(line, &mut scan);
            }
            continue;
        };
        scan.depth = 0;
        let tag = fence.get(1).map_or("", |m| m.as_str());
        let rest = fence.get(2).map_or("", |m| m.as_str());
        if let Some(lines) = body.take() {
            if !script {
                blocks.push(lines.join("\n"));
            }
            script = false;
            continue;
        }
        if rest.contains("```") {
            continue;
        }
        script = tag.eq_ignore_ascii_case("openui-js");
        body = Some(opener_code(tag, rest).into_iter().collect());
    }
    if let Some(lines) = body
        && !script
    {
        blocks.push(lines.join("\n"));
    }
    if blocks.iter().any(|b| starts_program(b)) {
        return blocks.join("\n");
    }
    let unfenced = outside.iter().any(|l| starts_statement(l));
    if unfenced || blocks.iter().all(|b| js::trim(b).is_empty()) { outside.join("\n") } else { blocks.join("\n") }
}

/// `//` and `#` comments stripped, outside strings (which may span lines).
pub fn strip_comments(input: &str) -> String {
    let mut in_str: Option<u8> = None;
    let lines: Vec<String> = input
        .split('\n')
        .map(|line| {
            let b = line.as_bytes();
            let mut i = 0;
            while i < b.len() {
                let c = b[i];
                if let Some(q) = in_str {
                    if c == b'\\' && i + 1 < b.len() {
                        i += 2;
                        continue;
                    }
                    if c == q {
                        in_str = None;
                    }
                    i += 1;
                    continue;
                }
                if c == b'"' || c == b'\'' {
                    in_str = Some(c);
                } else if (c == b'/' && b.get(i + 1) == Some(&b'/')) || c == b'#' {
                    return js::trim_end(&line[..i]).to_string();
                }
                i += 1;
            }
            line.to_string()
        })
        .collect();
    lines.join("\n")
}

/// Fences, comments and surrounding whitespace removed.
pub fn prepare(input: &str) -> String {
    js::trim(&strip_comments(&strip_fences(js::trim(input)))).to_string()
}

/// `input` with an open string and open brackets closed; whether anything was open.
pub fn auto_close(input: &str) -> (String, bool) {
    let mut stack: Vec<u8> = Vec::new();
    let mut in_str: Option<u8> = None;
    let mut esc = false;
    for &c in input.as_bytes() {
        if esc {
            esc = false;
            continue;
        }
        if c == b'\\' && in_str.is_some() {
            esc = true;
            continue;
        }
        if let Some(q) = in_str {
            if c == q {
                in_str = None;
            }
            continue;
        }
        match c {
            b'"' | b'\'' => in_str = Some(c),
            b'(' | b'[' | b'{' => stack.push(c),
            b')' if stack.last() == Some(&b'(') => {
                stack.pop();
            }
            b']' if stack.last() == Some(&b'[') => {
                stack.pop();
            }
            b'}' if stack.last() == Some(&b'{') => {
                stack.pop();
            }
            _ => {}
        }
    }
    if in_str.is_none() && stack.is_empty() {
        return (input.to_string(), false);
    }
    let mut out = input.to_string();
    if let Some(q) = in_str {
        if esc {
            out.push('\\');
        }
        out.push(q as char);
    }
    for open in stack.iter().rev() {
        out.push(match open {
            b'(' => ')',
            b'[' => ']',
            _ => '}',
        });
    }
    (out, true)
}
