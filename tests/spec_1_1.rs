//! What OpenUI Lang 1.1 added over 1.0 (spec/language.md), which the upstream fixtures (1.0) do
//! not cover yet: fence extraction, maths over lists, expression defaults, query order and cycles.

use openui_lang::library::Library;
use openui_lang::parse::{Parsed, parse};
use openui_lang::value::Value;
use serde_json::json;

fn library() -> Library {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/openui-1.0/library.json");
    Library::from_text(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn codes(p: &Parsed) -> Vec<&'static str> {
    p.errors.iter().map(|e| e.code).collect()
}

fn state(p: &Parsed, name: &str) -> serde_json::Value {
    p.state.get(name).cloned().unwrap_or(Value::Null).to_json()
}

/// §1.1 step 1: fences.
#[test]
fn fence_extraction() {
    let lib = library();
    // A block tagged `openui-js` is a script, not the program.
    let p = parse("Here:\n```openui-js\nlet x = 1\n```\n```openui\nroot = Stack([])\n```", &lib);
    assert!(p.root.is_some(), "{:?}", codes(&p));
    assert!(codes(&p).is_empty(), "{:?}", codes(&p));
    // Three backticks closing on the same line are inline code; code may follow the tag.
    let p = parse("Use ```x``` inline\n```openui root = Stack([])\n```", &lib);
    assert!(p.root.is_some(), "{:?}", codes(&p));
    // A stray closing fence and a `js` block after the program: the text outside is the program.
    let p = parse("root = Stack([])\n```\n```js\nfoo()\n```", &lib);
    assert!(p.root.is_some(), "{:?}", codes(&p));
}

/// §3.4: `@Round`, `@Abs`, `@Floor`, `@Ceil` over lists, nested ones included; null gives 0.
#[test]
fn maths_over_lists() {
    let lib = library();
    let p = parse(
        "$r = @Round([1.26, [2.55, null]], 1)\n$f = @Floor([1.9, -1.1])\n$c = @Ceil([1.1])\n$a = @Abs([-2, [-3]])\nroot = Stack([])",
        &lib,
    );
    assert_eq!(state(&p, "$r"), json!([1.3, [2.6, 0]]));
    assert_eq!(state(&p, "$f"), json!([1, -2]));
    assert_eq!(state(&p, "$c"), json!([2]));
    assert_eq!(state(&p, "$a"), json!([2, [3]]));
}

/// §5: an expression default is worked out once, at parse, reading only states declared before it.
#[test]
fn expression_defaults() {
    let lib = library();
    let p = parse(
        "$a = 2\n$total = 1 + 2\n$tax = $a * 0.5\n$late = $b\n$b = 5\n$list = [$a, {x: $a + 1}]\nroot = Stack([])",
        &lib,
    );
    assert_eq!(state(&p, "$total"), json!(3));
    assert_eq!(state(&p, "$tax"), json!(1));
    assert_eq!(state(&p, "$late"), json!(null), "declared after it");
    assert_eq!(state(&p, "$list"), json!([2, {"x": 3}]));
}

/// §6.1: queries that read each other's results never run, and say so.
#[test]
fn query_cycle() {
    let lib = library();
    let p = parse(
        "q1 = Query(\"t\", {x: q2.rows}, {rows: []})\nq2 = Query(\"t\", {x: q1.rows}, {rows: []})\nroot = Stack([])",
        &lib,
    );
    assert!(codes(&p).contains(&"query-cycle"), "{:?}", codes(&p));
    let p = parse("q1 = Query(\"t\", {x: q1.rows}, {rows: []})\nroot = Stack([])", &lib);
    assert!(codes(&p).contains(&"query-cycle"), "a query reading itself: {:?}", codes(&p));
    let p =
        parse("q1 = Query(\"t\", {}, {rows: []})\nq2 = Query(\"t\", {x: q1.rows}, {rows: []})\nroot = Stack([])", &lib);
    assert!(!codes(&p).contains(&"query-cycle"), "one waiting on another is fine: {:?}", codes(&p));
}
