//! A stored program (spec prompt.md §7): marker lines around its content, the page's context
//! (state, saved values) and its end. `]]>openui:content?library=my-lib%401` …
//! `]]>openui:context` … `]]>openui:end`.

use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;

use crate::runtime::SavedRead;
use crate::value::{Map, Value};

pub const PREFIX: &str = "]]>openui:";

static MARKER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\]\]>openui:([a-z]+)(?:\?(.*))?$").unwrap());
static CONTENT_AT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\]\]>openui:content(?:\?|\r?\n|$)").unwrap());
static CUT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\n](\]\]>[a-z:]*)$").unwrap());

/// A stored message, read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    /// The last `content` section's body, or the whole text when there is none.
    pub content: String,
    /// The `context` section: JSON when it parses, else its text.
    pub context: Option<serde_json::Value>,
    /// The winning `content` marker's attributes.
    pub attributes: IndexMap<String, String>,
    /// An `end` line follows the winning content.
    pub end: bool,
}

/// What a page keeps with its stored message: the state the person changed, and the query
/// results it read (shown again, with when they were read, until live ones come).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KeptState {
    pub state: Map,
    pub saved: IndexMap<String, SavedRead>,
}

impl KeptState {
    /// As a message's `context`: `[state]`, as OpenUI's React chat stores an assistant message's
    /// state, with the saved reads in a second element React leaves alone:
    /// `[state, {"saved": {id: {args, atMs, value}}}]`.
    pub fn to_context(&self) -> serde_json::Value {
        let state = Value::Map(self.state.clone()).to_json();
        if self.saved.is_empty() {
            return serde_json::json!([state]);
        }
        let saved: serde_json::Map<String, serde_json::Value> = self
            .saved
            .iter()
            .map(|(id, s)| {
                let read = serde_json::json!({ "args": s.args.to_json(), "atMs": s.at_ms, "value": s.value.to_json() });
                (id.clone(), read)
            })
            .collect();
        serde_json::json!([state, { "saved": saved }])
    }

    /// From a message's `context`, written by [`to_context`](Self::to_context) or by React
    /// (`[state]`, or the state object alone). `None` when it holds no state.
    pub fn from_context(context: &serde_json::Value) -> Option<KeptState> {
        let (state, rest) = match context {
            serde_json::Value::Array(items) => (items.first()?.as_object()?, items.get(1)),
            serde_json::Value::Object(state) => (state, None),
            _ => return None,
        };
        let state = state.iter().map(|(k, v)| (k.clone(), Value::from_json(v))).collect();
        let saved = rest
            .and_then(|r| r.get("saved"))
            .and_then(serde_json::Value::as_object)
            .into_iter()
            .flatten()
            .map(|(id, read)| {
                let field = |k: &str| read.get(k).map_or(Value::Null, Value::from_json);
                let at_ms = read.get("atMs").and_then(serde_json::Value::as_u64).unwrap_or(0);
                (id.clone(), SavedRead { args: field("args"), at_ms, value: field("value").into() })
            })
            .collect();
        Some(KeptState { state, saved })
    }
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => out.push(b as char),
            b' ' => out.push('+'),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn decode(s: &str) -> String {
    let s = s.replace('+', " ");
    let b = s.as_bytes();
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push(h * 16 + l);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or(s)
}

fn attributes(query: &str) -> IndexMap<String, String> {
    let mut out = IndexMap::new();
    for pair in query.split('&') {
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (decode(k), decode(v)),
            None => (decode(pair), String::new()),
        };
        if !k.is_empty() {
            out.insert(k, v);
        }
    }
    out
}

/// Splits a stored message. `streaming`: a last line that may be a marker cut mid-stream is
/// held back.
pub fn read(raw: &str, streaming: bool) -> Message {
    if !raw.contains("]]>") {
        let nl = raw.rfind('\n');
        let last = &raw[nl.map_or(0, |n| n + 1)..];
        let held = streaming && !last.is_empty() && PREFIX.starts_with(last);
        let content = if held { raw[..nl.unwrap_or(0)].trim_end_matches('\r').to_string() } else { raw.to_string() };
        return Message { content, ..Message::default() };
    }
    // A regenerated response writes its content line right after the cut-off text.
    let mut text = String::with_capacity(raw.len());
    let mut last = 0;
    for m in CONTENT_AT.find_iter(raw) {
        text.push_str(&raw[last..m.start()]);
        if m.start() > 0 && raw.as_bytes()[m.start() - 1] != b'\n' {
            text.push('\n');
        }
        last = m.start();
    }
    text.push_str(&raw[last..]);
    if streaming
        && let Some(cut) = CUT.captures(&text)
        && format!("{PREFIX}content").starts_with(&cut[1])
    {
        let at = cut.get(1).unwrap().start();
        text.truncate(at);
    }
    let mut lines: Vec<&str> = text.split('\n').collect();
    let last_line = *lines.last().unwrap_or(&"");
    let held = streaming && !last_line.is_empty() && (last_line.starts_with(PREFIX) || PREFIX.starts_with(last_line));
    if held {
        lines.pop();
    }
    struct Section {
        kind: Option<String>,
        attrs: IndexMap<String, String>,
        lines: Vec<String>,
    }
    let mut sections = vec![Section { kind: None, attrs: IndexMap::new(), lines: Vec::new() }];
    let close = |sections: &mut Vec<Section>| {
        if let Some(l) = sections.last_mut().and_then(|s| s.lines.last_mut())
            && l.ends_with('\r')
        {
            l.pop();
        }
    };
    let mut end_at: isize = -1;
    for (i, line) in lines.iter().enumerate() {
        let Some(m) = MARKER.captures(line.trim_end_matches('\r')) else {
            sections.last_mut().unwrap().lines.push(line.to_string());
            continue;
        };
        close(&mut sections);
        if &m[1] == "end" {
            end_at = sections.len() as isize - 1;
            if i + 2 == lines.len() && lines[i + 1].is_empty() {
                break;
            }
            continue;
        }
        sections.push(Section {
            kind: Some(m[1].to_string()),
            attrs: attributes(m.get(2).map_or("", |q| q.as_str())),
            lines: Vec::new(),
        });
    }
    if held {
        close(&mut sections);
    }
    let win = sections.iter().rposition(|s| s.kind.as_deref() == Some("content")).unwrap_or(0);
    let ctx = sections.iter().rposition(|s| s.kind.as_deref() == Some("context"));
    let context = ctx.filter(|&c| c > win).map(|c| {
        let body = sections[c].lines.join("\n");
        serde_json::from_str(&body).unwrap_or(serde_json::Value::String(body))
    });
    Message {
        content: sections[win].lines.join("\n"),
        context,
        attributes: sections[win].attrs.clone(),
        end: end_at >= win as isize,
    }
}

/// Writes a stored message with its marker lines.
pub fn write(
    content: &str,
    context: Option<&serde_json::Value>,
    attrs: &IndexMap<String, String>,
    end: bool,
) -> String {
    let query: Vec<String> = attrs.iter().map(|(k, v)| format!("{}={}", encode(k), encode(v))).collect();
    let mut out = format!(
        "{PREFIX}content{}\n{content}",
        if query.is_empty() { String::new() } else { format!("?{}", query.join("&")) }
    );
    if let Some(ctx) = context {
        let body = match ctx {
            serde_json::Value::String(s) => s.clone(),
            v => v.to_string(),
        };
        out.push_str(&format!("\n{PREFIX}context\n{body}"));
    }
    if end {
        out.push_str(&format!("\n{PREFIX}end"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let mut attrs = IndexMap::new();
        attrs.insert("library".to_string(), "my-lib@1".to_string());
        let ctx = serde_json::json!({"state": {"$tab": "a"}});
        let text = write("root = Stack([])", Some(&ctx), &attrs, true);
        assert!(text.starts_with("]]>openui:content?library=my-lib%401\n"));
        let m = read(&text, false);
        assert_eq!(m.content, "root = Stack([])");
        assert_eq!(m.context, Some(ctx));
        assert_eq!(m.attributes["library"], "my-lib@1");
        assert!(m.end);
    }

    #[test]
    fn kept_state_round_trips_through_the_context() {
        let mut kept = KeptState::default();
        kept.state.insert("$tab".into(), Value::Str("b".into()));
        kept.saved.insert("q".into(), SavedRead { args: Value::Null, at_ms: 7, value: Value::Num(1.0).into() });
        let text = write("root = Stack([])", Some(&kept.to_context()), &IndexMap::new(), true);
        let context = read(&text, false).context.unwrap();
        assert_eq!(KeptState::from_context(&context), Some(kept));
        // React's own `[state]` reads as state alone.
        let react = KeptState::from_context(&serde_json::json!([{ "$tab": "c" }])).unwrap();
        assert_eq!(react.state["$tab"], Value::Str("c".into()));
        assert!(react.saved.is_empty());
    }

    #[test]
    fn holds_back_a_cut_marker() {
        let m = read("root = Stack([])\n]]>open", true);
        assert_eq!(m.content, "root = Stack([])");
        let m = read("root = Stack([])", true);
        assert_eq!(m.content, "root = Stack([])");
    }
}
