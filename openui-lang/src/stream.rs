//! Streaming (spec §4): a valid render after every chunk. Completed statements are parsed once and
//! kept; only the pending tail is parsed again, closed as needed.

use std::collections::HashSet;

use indexmap::IndexMap;

use crate::js;
use crate::library::Library;
use crate::parse::{Parsed, PartialRef, Statement, build, insert, statements};
use crate::source::{auto_close, prepare};

/// A text arriving a chunk at a time.
#[derive(Default)]
pub struct Stream {
    buf: String,
    /// `buf` prepared (fences and comments out): completion is found in this.
    cleaned: String,
    /// How far into `cleaned` is completed.
    done_to: usize,
    done: IndexMap<String, Statement>,
    done_count: usize,
}

impl Stream {
    pub fn new() -> Stream {
        Stream::default()
    }

    /// Adds `chunk`; `complete` once the stream has ended.
    pub fn push(&mut self, chunk: &str, complete: bool, lib: &Library) -> Parsed {
        self.buf.push_str(chunk);
        self.result(complete, lib)
    }

    /// The whole text so far: appended to what came before, else started again.
    pub fn set(&mut self, text: &str, complete: bool, lib: &Library) -> Parsed {
        if !text.starts_with(&self.buf) {
            *self = Stream::default();
        }
        let delta = text[self.buf.len()..].to_string();
        self.buf.push_str(&delta);
        self.result(complete, lib)
    }

    pub fn text(&self) -> &str {
        &self.buf
    }

    fn add(&mut self, text: &str) {
        let t = js::trim(text);
        if t.is_empty() {
            return;
        }
        for s in statements(t) {
            insert(&mut self.done, s);
            self.done_count += 1;
        }
    }

    fn refresh(&mut self) {
        let next = prepare(&self.buf);
        let prefix = &self.cleaned[..self.done_to.min(self.cleaned.len())];
        if !next.starts_with(prefix) {
            self.done_to = 0;
            self.done.clear();
            self.done_count = 0;
        }
        self.cleaned = next;
    }

    /// Moves newly completed statements into `done`; where the pending one starts.
    fn scan(&mut self) -> usize {
        let cleaned = std::mem::take(&mut self.cleaned);
        let b = cleaned.as_bytes();
        let (mut depth, mut ternary) = (0i32, 0i32);
        let mut in_str: Option<u8> = None;
        let mut esc = false;
        let mut start = self.done_to;
        let mut i = self.done_to;
        while i < b.len() {
            let c = b[i];
            if esc {
                esc = false;
            } else if c == b'\\' && in_str.is_some() {
                esc = true;
            } else if let Some(q) = in_str {
                if c == q {
                    in_str = None;
                }
            } else if c == b'"' || c == b'\'' {
                in_str = Some(c);
            } else if matches!(c, b'(' | b'[' | b'{') {
                depth += 1;
            } else if matches!(c, b')' | b']' | b'}') {
                depth = (depth - 1).max(0);
            } else if c == b'?' && depth == 0 {
                ternary += 1;
            } else if c == b':' && depth == 0 && ternary > 0 {
                ternary -= 1;
            } else if c == b'\n' && depth <= 0 && ternary <= 0 {
                let mut peek = i + 1;
                while peek < b.len() && matches!(b[peek], b' ' | b'\t' | b'\r' | b'\n') {
                    peek += 1;
                }
                let continues = peek < b.len() && (b[peek] == b'?' || (b[peek] == b':' && ternary > 0));
                if !continues {
                    let text = cleaned[start..i].to_string();
                    self.add(&text);
                    start = i + 1;
                    self.done_to = i + 1;
                }
            }
            i += 1;
        }
        self.cleaned = cleaned;
        start
    }

    /// The program so far.
    pub fn result(&mut self, complete: bool, lib: &Library) -> Parsed {
        self.refresh();
        let pending_start = self.scan();
        let pending = js::trim(&self.cleaned[pending_start.min(self.cleaned.len())..]).to_string();
        if pending.is_empty() {
            if self.done_count == 0 {
                return Parsed { incomplete: true, ..Parsed::default() };
            }
            return build(self.done.clone(), false, !complete, self.done_count, lib, None);
        }
        let (closed, incomplete) = auto_close(&pending);
        let list = statements(&closed);
        if list.is_empty() {
            if self.done_count == 0 {
                return Parsed { incomplete, ..Parsed::default() };
            }
            return build(self.done.clone(), incomplete, !complete, self.done_count, lib, None);
        }
        let n = list.len();
        let mut all = self.done.clone();
        let mut pending_ids = HashSet::new();
        for s in list {
            // A statement that needed closing never replaces a completed one.
            if self.done.contains_key(s.id()) && incomplete {
                continue;
            }
            pending_ids.insert(s.id().to_string());
            insert(&mut all, s);
        }
        // A `$name` ending the text may still be growing (`$d` of `$dishes`).
        let tail = if complete { None } else { trailing_state(&self.buf) };
        let partial =
            tail.filter(|t| pending.ends_with(t.as_str()) && !mentions(&pending[..pending.len() - t.len()], t));
        let partial = partial.map(|name| PartialRef { name, statements: pending_ids });
        build(all, incomplete, !complete, self.done_count + n, lib, partial.as_ref())
    }
}

/// `/\$\w+$/`: a `$name` at the very end.
fn trailing_state(buf: &str) -> Option<String> {
    let b = buf.as_bytes();
    let mut i = b.len();
    while i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_') {
        i -= 1;
    }
    (i > 0 && i < b.len() && b[i - 1] == b'$').then(|| buf[i - 1..].to_string())
}

/// `text` has `name` not followed by a word character.
fn mentions(text: &str, name: &str) -> bool {
    text.match_indices(name)
        .any(|(at, _)| text.as_bytes().get(at + name.len()).is_none_or(|c| !(c.is_ascii_alphanumeric() || *c == b'_')))
}
