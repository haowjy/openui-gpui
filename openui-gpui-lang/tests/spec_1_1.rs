//! What OpenUI Lang 1.1 added over 1.0 (spec/language.md), which the upstream fixtures (1.0) do
//! not cover yet: fence extraction, maths over lists, expression defaults, query order and cycles.

use std::sync::Arc;

use openui_gpui_lang::library::Library;
use openui_gpui_lang::parse::{Parsed, parse};
use openui_gpui_lang::runtime::{Effect, Reply, Runtime};
use openui_gpui_lang::value::Value;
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

fn fetched(fx: &[Effect]) -> Vec<(u64, String, serde_json::Value)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Fetch { id, tool, args, .. } => Some((*id, tool.clone(), args.to_json())),
            _ => None,
        })
        .collect()
}

/// §6.1: a query reading another's result waits for it, runs with it, and runs again when it changes.
#[test]
fn a_query_waits_for_the_query_it_reads() {
    let lib = Arc::new(library());
    let mut rt = Runtime::new(lib.clone());
    let program = "root = Stack([Metric(\"n\", @Count(details.rows))])\nfirst = Query(\"a\", {}, {id: null})\ndetails = Query(\"b\", {id: first.id}, {rows: []})";
    let fx = fetched(&rt.set_program(parse(program, &lib), Reply::Ended));
    assert_eq!(fx.iter().map(|f| f.1.as_str()).collect::<Vec<_>>(), ["a"], "b waits for a");
    let fx = fetched(&rt.deliver(fx[0].0, Ok(Value::from_json(&json!({"id": 7}))), 1));
    assert_eq!(fx.len(), 1, "{fx:?}");
    assert_eq!((fx[0].1.as_str(), &fx[0].2), ("b", &json!({"id": 7})));
    rt.deliver(fx[0].0, Ok(Value::from_json(&json!({"rows": [1, 2]}))), 2);
    // a answers again with a new id: b runs again with it.
    let again = fetched(&rt.refresh());
    let a = again.iter().find(|f| f.1 == "a").expect("a refreshed");
    let fx = fetched(&rt.deliver(a.0, Ok(Value::from_json(&json!({"id": 8}))), 3));
    assert!(fx.iter().any(|f| f.1 == "b" && f.2 == json!({"id": 8})), "{fx:?}");
}

/// §6.1: a `$variable` reached through a referenced statement runs the query again.
#[test]
fn state_through_a_statement_refetches() {
    let lib = Arc::new(library());
    let mut rt = Runtime::new(lib.clone());
    let program = "root = Stack([])\n$q = \"all\"\nfilter = $q\nruns = Query(\"runs\", {filter: filter}, {rows: []})";
    let fx = fetched(&rt.set_program(parse(program, &lib), Reply::Ended));
    assert_eq!(fx.len(), 1);
    assert_eq!(fx[0].2, json!({"filter": "all"}));
    let fx = fetched(&rt.write("$q", Value::Str("mine".into())));
    assert_eq!(fx.len(), 1, "{fx:?}");
    assert_eq!(fx[0].2, json!({"filter": "mine"}));
}

/// lang-core 1.2 (openui#1691) writes a shared prop type once in `$defs` and points each prop at
/// it; such a library loads, and the named type is checked like an inline one.
#[test]
fn named_prop_types() {
    let spec = json!({
        "id": "named", "version": "1.0.0", "root": "Stack",
        "schema": {
            "properties": {"Stack": {"$ref": "#/$defs/Stack"}, "Badge": {"$ref": "#/$defs/Badge"}},
            "$defs": {
                "Tone": {"type": "string", "enum": ["calm", "loud"]},
                "Stack": {"type": "object", "properties": {"children": {"type": "array", "items": {}}}, "required": ["children"]},
                "Badge": {"type": "object", "properties": {"text": {"type": "string"}, "tone": {"$ref": "#/$defs/Tone"}}, "required": ["text"]}
            }
        },
        "components": {
            "Stack": {"signature": "Stack(children: any[])", "description": "A column"},
            "Badge": {"signature": "Badge(text: string, tone?: Tone)", "description": "A label"}
        }
    });
    let lib = Library::from_text(&spec.to_string()).unwrap();
    let good = parse("root = Stack([Badge(\"ok\", \"calm\")])", &lib);
    assert!(codes(&good).is_empty(), "{:?}", codes(&good));
    let bad = parse("root = Stack([Badge(\"ok\", \"shouty\")])", &lib);
    assert!(codes(&bad).contains(&"type-mismatch"), "{:?}", codes(&bad));
}
