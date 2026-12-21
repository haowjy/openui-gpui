//! Incremental syntax highlighting for Markdown fences and OpenUI CodeBlock.

use std::{
    collections::HashMap,
    ops::Range,
    sync::{Arc, LazyLock, Mutex},
};

use gpui::{HighlightStyle, SharedString};
use gpui_base::{input::HighlightStyleResolver, text::CodeBlock};
use gpui_component::highlighter::HighlightTheme;
use syntect::{
    parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet},
    util::LinesWithEndings,
};

#[cfg(not(target_family = "wasm"))]
static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);

// The web build uses the smaller stock grammar set and compiles regexes on demand.
#[cfg(target_family = "wasm")]
static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);

// The browser's dispatcher is single-threaded: a warm-up there would run on the UI thread.
#[cfg(target_family = "wasm")]
pub(crate) fn warm(_: &gpui::App) {}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn warm(cx: &gpui::App) {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        cx.background_executor()
            .spawn(async {
                // Syntect compiles regexes lazily inside the shared syntax definitions.
                // Enter the common grammars' normal contexts here, not on the first draw.
                for (language, sample) in [
                    ("bash", "export VALUE=\"hello $HOME\"; printf '%s\\n' \"$VALUE\"\n"),
                    ("sh", "echo \"$HOME\"\n"),
                    ("rust", "fn main() { let n = 1; println!(\"{n}\"); }\n"),
                    ("python", "def hello(name): return f\"Hello {name}\"\n"),
                    ("javascript", "const hello = (name) => `Hello ${name}`;\n"),
                    ("typescript", "const hello = (name: string): string => `Hello ${name}`;\n"),
                    ("json", "{\"ok\": true, \"count\": 1}\n"),
                    ("yaml", "name: 'OpenUI' # title\n"),
                    ("toml", "name = \"OpenUI\" # title\n"),
                    ("sql", "SELECT name FROM items WHERE id = 1;\n"),
                    ("html", "<p class=\"title\">OpenUI</p>\n"),
                    ("css", ".title { color: #123456; }\n"),
                    ("go", "func hello(name string) string { return \"Hello \" + name }\n"),
                ] {
                    if let Some(syntax) = find_syntax(language) {
                        let _ = ParseState::new(syntax).parse_line(sample, &SYNTAXES);
                    }
                }
            })
            .detach();
    });
}

type Highlighter = Arc<dyn Fn(&CodeBlock) -> Vec<(Range<usize>, HighlightStyle)> + Send + Sync>;

/// Owned by one keyed TextView, not shared between replies or unrelated fences. The mutex is
/// required by Base's Send + Sync callback; there is no background access to a view's cache.
pub(super) struct Syntax {
    cache: Arc<Mutex<Cache>>,
    highlight: Highlighter,
}

impl Syntax {
    pub(super) fn new(theme: Arc<HighlightTheme>) -> Self {
        let cache = Arc::new(Mutex::new(Cache { source: SharedString::default(), blocks: HashMap::new(), theme }));
        let highlight = callback(cache.clone());
        Self { cache, highlight }
    }

    pub(super) fn update(&mut self, text: &SharedString, theme: &Arc<HighlightTheme>) -> Highlighter {
        let mut cache = self.cache.lock().unwrap();
        if cache.source != *text {
            // Earlier fences keep their starting offset on append; anything after an edit
            // loses its old identity. The current fence may have shrunk, in which case its
            // cached completed lines are checked again when Base supplies the new code.
            let prefix = common_prefix(cache.source.as_bytes(), text.as_bytes());
            cache.blocks.retain(|start, block| *start < prefix && block.code.len() <= text.len() - *start);
            cache.source = text.clone();
        }
        if !Arc::ptr_eq(&cache.theme, theme) {
            // Base caches styles by callback identity, so a theme change replaces the Arc.
            // The lexical cache itself does not depend on the theme.
            cache.theme = theme.clone();
            self.highlight = callback(self.cache.clone());
        }
        self.highlight.clone()
    }
}

fn callback(cache: Arc<Mutex<Cache>>) -> Highlighter {
    Arc::new(move |block| cache.lock().unwrap().highlight(block))
}

struct Cache {
    source: SharedString,
    blocks: HashMap<usize, Block>,
    theme: Arc<HighlightTheme>,
}

impl Cache {
    fn highlight(&mut self, block: &CodeBlock) -> Vec<(Range<usize>, HighlightStyle)> {
        let Some(language) = block.lang() else { return Vec::new() };
        let Some(syntax) = find_syntax(language.as_ref()) else { return Vec::new() };
        let code = block.code();
        let Some(span) = block.span.filter(|span| span.start < self.source.len()) else {
            return Block::new(syntax).styles(code, &*self.theme);
        };
        let entry = self.blocks.entry(span.start).or_insert_with(|| Block::new(syntax));
        if !std::ptr::eq(entry.syntax, syntax) || !code.starts_with(&entry.code[..entry.complete]) {
            *entry = Block::new(syntax);
        }
        entry.styles(code, &*self.theme)
    }
}

fn common_prefix(a: &[u8], b: &[u8]) -> usize {
    if b.starts_with(a) {
        return a.len();
    }
    a.iter().zip(b).take_while(|(a, b)| a == b).count()
}

type Span = (Range<usize>, &'static str);

#[derive(Clone)]
struct Grammar {
    parser: ParseState,
    scopes: ScopeStack,
}

struct Block {
    syntax: &'static SyntaxReference,
    code: SharedString,
    /// Keep the last complete line and open line provisional. When a partial closing fence
    /// becomes a real fence, Markdown erases the preceding newline from its code body.
    complete: usize,
    grammar: Grammar,
    spans: Vec<Span>,
    names: HashMap<Scope, Option<&'static str>>,
}

impl Block {
    fn new(syntax: &'static SyntaxReference) -> Self {
        Self {
            syntax,
            code: SharedString::default(),
            complete: 0,
            grammar: Grammar { parser: ParseState::new(syntax), scopes: ScopeStack::new() },
            spans: Vec::new(),
            names: HashMap::new(),
        }
    }

    fn styles(
        &mut self,
        code: SharedString,
        theme: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let tail = &code[self.complete..];
        if let Some((last, _)) = tail.rmatch_indices('\n').nth(1) {
            for line in LinesWithEndings::from(&tail[..=last]) {
                self.grammar.line(line, self.complete, &mut self.spans, &mut self.names);
                self.complete += line.len();
            }
        }
        let mut spans = self.spans.clone();
        let mut grammar = self.grammar.clone();
        let mut offset = self.complete;
        for line in LinesWithEndings::from(&code[self.complete..]) {
            grammar.line(line, offset, &mut spans, &mut self.names);
            offset += line.len();
        }
        self.code = code;
        spans.into_iter().filter_map(|(range, name)| Some((range, theme.style(name)?))).collect()
    }
}

impl Grammar {
    fn line(
        &mut self,
        line: &str,
        offset: usize,
        spans: &mut Vec<Span>,
        names: &mut HashMap<Scope, Option<&'static str>>,
    ) {
        let Ok(operations) = self.parser.parse_line(line, &SYNTAXES) else { return };
        let mut push = |start, end, scopes: &ScopeStack| {
            if start == end {
                return;
            }
            let Some(name) = scopes
                .scopes
                .iter()
                .rev()
                .find_map(|scope| *names.entry(*scope).or_insert_with(|| semantic_name(*scope)))
            else {
                return;
            };
            let range = offset + start..offset + end;
            if let Some((last, previous)) = spans.last_mut()
                && last.end == range.start
                && *previous == name
            {
                last.end = range.end;
            } else {
                spans.push((range, name));
            }
        };
        let mut cursor = 0;
        for (index, operation) in operations {
            push(cursor, index, &self.scopes);
            let _ = self.scopes.apply(&operation);
            cursor = index;
        }
        push(cursor, line.len(), &self.scopes);
    }
}

fn find_syntax(language: &str) -> Option<&'static SyntaxReference> {
    // Keep the accepted language names in step with gpui-component 0.13.
    let lower = language.to_lowercase();
    let canonical = match lower.as_str() {
        "text" | "plain" | "plaintext" => return None,
        "jsonc" => "json",
        "sh" => "bash",
        "c++" => "cpp",
        "cs" => "csharp",
        "scss" => "css",
        "ex" => "elixir",
        "js" => "javascript",
        "kt" | "kts" | "ktm" => "kotlin",
        "makefile" => "make",
        "md" | "mdx" => "markdown",
        "markdown-inline" => "markdown_inline",
        "php3" | "php4" | "php5" | "phtml" => "php",
        "protobuf" => "proto",
        "py" | "pyi" => "python",
        "rb" => "ruby",
        "rs" => "rust",
        "ts" => "typescript",
        "yml" => "yaml",
        _ => &lower,
    };
    let fallback = match canonical {
        "csharp" => "cs",
        "make" => "Makefile",
        "markdown_inline" => "md",
        "embedded_template" | "ejs" => "erb",
        _ => canonical,
    };
    let lookup = |token| SYNTAXES.find_syntax_by_token(token);
    lookup(language)
        .or_else(|| lookup(canonical))
        .or_else(|| lookup(fallback))
        .filter(|syntax| syntax.name != "Plain Text")
}

/// Translate a TextMate scope into a theme token. Order narrower scopes before their parents;
/// scopes with no visible color let the enclosing scope determine the style.
fn semantic_name(scope: Scope) -> Option<&'static str> {
    let scope = scope.build_string();
    let matches = |prefix| scope.strip_prefix(prefix).is_some_and(|tail| tail.is_empty() || tail.starts_with('.'));
    let transparent =
        ["meta", "source", "text", "invalid", "punctuation.definition.string", "punctuation.definition.comment"];
    if transparent.into_iter().any(matches) {
        return None;
    }
    if matches("storage.type") {
        let declarations = [
            "class",
            "enum",
            "function",
            "impl",
            "interface",
            "module",
            "namespace",
            "struct",
            "trait",
            "type",
            "let",
            "var",
            "const",
        ];
        return Some(if declarations.iter().any(|part| scope.contains(part)) { "keyword" } else { "type" });
    }
    const RULES: &[(&str, &[&str])] = &[
        ("comment.doc", &["comment.block.documentation", "comment.line.documentation"]),
        ("comment", &["comment"]),
        ("string.escape", &["constant.character.escape"]),
        ("string.regex", &["string.regexp"]),
        ("string", &["string"]),
        ("number", &["constant.numeric"]),
        ("boolean", &["constant.language.boolean"]),
        ("constant", &["constant", "support.constant", "entity.name.constant"]),
        ("operator", &["keyword.operator"]),
        ("preproc", &["keyword.control.import"]),
        ("keyword", &["keyword", "storage.modifier"]),
        ("function", &["entity.name.function", "support.function", "variable.function"]),
        (
            "type",
            &[
                "entity.name.type",
                "entity.name.class",
                "entity.name.struct",
                "entity.name.enum",
                "entity.name.trait",
                "entity.name.interface",
                "entity.other.inherited-class",
                "support.type",
                "support.class",
            ],
        ),
        ("tag", &["entity.name.tag"]),
        ("attribute", &["entity.other.attribute-name"]),
        ("label", &["entity.name.label"]),
        ("title", &["entity.name.section", "markup.heading"]),
        ("variable.special", &["variable.language"]),
        ("property", &["variable.other.member", "variable.other.property", "support.variable.property"]),
        ("variable", &["variable"]),
        ("emphasis.strong", &["markup.bold"]),
        ("emphasis", &["markup.italic"]),
        ("link_uri", &["markup.underline.link"]),
        ("text.literal", &["markup.raw"]),
        ("punctuation.list_marker", &["markup.list"]),
        ("punctuation.bracket", &["punctuation.section", "punctuation.definition.block"]),
        ("punctuation.delimiter", &["punctuation.separator", "punctuation.terminator"]),
        ("punctuation", &["punctuation"]),
    ];
    RULES.iter().find_map(|(token, prefixes)| prefixes.iter().any(|p| matches(*p)).then_some(*token))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streamed_fences_match_full_highlighting_at_every_boundary() {
        const MARKDOWN: &str = r####"Release steps

```bash
set -euo pipefail
printf '🧪 version: %s
' "$(tool --version)"
cat <<'EOF_SCRIPT'
a literal $HOME
EOF_SCRIPT
```

Configuration:

```rust
fn main() {
    // Unicode byte offsets, an unfinished token and a multi-line context.
    let msg = r##"café
and more"##;
    println!("{msg}");
}
```
 "####;
        let mut fences = MARKDOWN.split("```");
        let theme = HighlightTheme::default_light();
        while let Some(fence) = fences.nth(1) {
            let (language, code) = fence.split_once('\n').unwrap();
            let syntax = find_syntax(language).unwrap();
            let mut growing = Block::new(syntax);
            for end in code.char_indices().map(|(at, _)| at).chain([code.len()]) {
                let prefix: SharedString = code[..end].into();
                assert_eq!(
                    growing.styles(prefix.clone(), &*theme),
                    Block::new(syntax).styles(prefix, &*theme),
                    "{language} at byte {end}"
                );
            }
            assert!(!growing.styles(format!("{code}``").into(), &*theme).is_empty());
            // Closing the Markdown fence strips the final newline and the partial marker.
            let closed: SharedString = code.strip_suffix('\n').unwrap().into();
            assert_eq!(growing.styles(closed.clone(), &*theme), Block::new(syntax).styles(closed, &*theme));
        }
    }
}
