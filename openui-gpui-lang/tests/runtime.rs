//! The running page beyond the upstream cases: saved values, stale answers and refresh timing.

use std::sync::Arc;

use openui_gpui_lang::library::Library;
use openui_gpui_lang::runtime::{Effect, Reply, Runtime, SavedRead};
use openui_gpui_lang::value::{Map, Value};
use openui_gpui_lang::{Stream, parse};

const PROGRAM: &str = r#"root = Stack([Metric("Failed", @Count(@Filter(runs.rows, "state", "==", "failed"))), Input("q", "Filter", $q)])
$q = "all"
runs = Query("runs", {filter: $q}, {rows: []}, 5)"#;

fn library() -> Library {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/openui-1.0/library.json");
    Library::from_text(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn stat(rt: &Runtime) -> Value {
    let (tree, problems) = rt.tree();
    assert!(problems.is_empty(), "{problems:?}");
    let tree = tree.unwrap();
    let Value::List(children) = &tree.props["children"] else { panic!() };
    let Value::Element(stat) = &children[0] else { panic!() };
    stat.props["value"].clone()
}

fn rows(states: &[&str]) -> Value {
    let rows: Vec<Value> =
        states.iter().map(|s| Value::Map(Map::from_iter([("state".to_string(), Value::Str(s.to_string()))]))).collect();
    Value::Map(Map::from_iter([("rows".to_string(), Value::List(rows))]))
}

fn fetches(fx: &[Effect]) -> Vec<(u64, Value)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Fetch { id, args, .. } => Some((*id, args.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn saved_values_show_until_live_ones_come() {
    let lib = Arc::new(library());
    let mut rt = Runtime::new(lib.clone());
    let saved =
        [("runs".to_string(), SavedRead { args: Value::Null, at_ms: 1, value: rows(&["failed", "failed", "done"]) })];
    rt.restore(&Map::new(), saved.into_iter().collect());
    let fx = rt.set_program(parse(PROGRAM, &lib), Reply::Ended);
    assert_eq!(stat(&rt), Value::Num(2.0), "saved values before the fetch");
    let (id, _) = fetches(&fx)[0].clone();
    assert_eq!(rt.read_at("runs"), Some(1), "as of the saved read");
    rt.deliver(id, Ok(rows(&["failed"])), 1000);
    assert_eq!(stat(&rt), Value::Num(1.0), "live values once they come");
    assert_eq!(rt.saved()["runs"].value, rows(&["failed"]));
    assert_eq!(rt.saved()["runs"].at_ms, 1000);
    // Refresh asks again even with nothing changed; a failure then shows, and retries.
    let again = fetches(&rt.refresh());
    assert_eq!(again.len(), 1);
    rt.deliver(again[0].0, Err(openui_gpui_lang::runtime::ToolError::Failed("offline".into())), 2000);
    assert!(rt.problems().iter().any(|p| p.code == "tool-error"));
    assert_eq!(stat(&rt), Value::Num(1.0), "the last good values stay");
    assert_eq!(fetches(&rt.refresh()).len(), 1);
    assert!(!rt.problems().iter().any(|p| p.code == "tool-error"));
}

#[test]
fn a_stale_answer_is_dropped_and_refresh_is_floored() {
    let lib = Arc::new(library());
    let mut rt = Runtime::new(lib.clone());
    rt.min_refresh_ms = 30_000;
    let first = fetches(&rt.set_program(parse(PROGRAM, &lib), Reply::Ended));
    let second = fetches(&rt.write("$q", Value::Str("mine".into())));
    assert_eq!(second.len(), 1);
    assert!(rt.deliver(first[0].0, Ok(rows(&["failed"])), 10).is_empty(), "answer for old args dropped");
    assert_eq!(stat(&rt), Value::Num(0.0));
    let fx = rt.deliver(second[0].0, Ok(rows(&["failed", "failed"])), 10);
    assert_eq!(stat(&rt), Value::Num(2.0));
    // refreshSeconds 5 is held to the 30 s floor.
    assert!(fx.contains(&Effect::Wake { at_ms: 30_010 }), "{fx:?}");
    assert!(fetches(&rt.tick(20_000)).is_empty());
    assert_eq!(fetches(&rt.tick(30_010)).len(), 1);
}

#[test]
fn finished_statement_schema_problems_appear_while_streaming() {
    // Raw JSON string (not `serde_json::json!`) so property order is preserved even when
    // `openui-gpui-lang` is tested standalone without `serde_json/preserve_order`.
    let spec = r##"{
        "id": "partial-report", "version": "1.0.0", "root": "Stack",
        "schema": {
            "properties": {
                "Stack": {"$ref": "#/$defs/Stack"},
                "Tag": {"$ref": "#/$defs/Tag"},
                "Chart": {"$ref": "#/$defs/Chart"}
            },
            "$defs": {
                "Stack": {
                    "type": "object",
                    "properties": {"children": {"type": "array", "items": {}}},
                    "required": ["children"]
                },
                "Tag": {
                    "type": "object",
                    "properties": {
                        "text": {"type": "string"},
                        "color": {"type": "string", "enum": ["gray", "green", "red"]}
                    },
                    "required": ["text"]
                },
                "Chart": {
                    "type": "object",
                    "properties": {
                        "config": {
                            "type": "object",
                            "properties": {"kind": {"type": "string"}, "data": {"type": "array"}},
                            "required": ["kind", "data"]
                        }
                    },
                    "required": ["config"]
                }
            }
        },
        "components": {
            "Stack": {"signature": "Stack(children: any[])", "description": "A column"},
            "Tag": {"signature": "Tag(text: string, color?: string)", "description": "A tag"},
            "Chart": {"signature": "Chart(config: object)", "description": "A chart"}
        }
    }"##;
    let lib = Library::from_text(spec).unwrap();

    // 1. Enum and required-key problems in finished statements appear immediately even while a
    //    later statement ends mid-string; the open statement's own enum stays held.
    let mut s = Stream::new();
    let p = s.push("root = Stack([bad, badObj, openTag])\n", false, &lib);
    assert!(p.errors.is_empty(), "{:?}", p.errors);

    // `bad` is still open: its partial enum waits.
    let p = s.push("bad = Tag(\"x\", \"pur", false, &lib);
    assert!(p.errors.is_empty(), "open statement enum should wait: {:?}", p.errors);

    // Completing `bad` while starting `badObj` mid-object: `bad`'s enum problem shows now,
    // `badObj`'s missing required key waits because `badObj` is still open.
    let p = s.push("ple\")\nbadObj = Chart({ kind: \"bar\"", false, &lib);
    assert_eq!(
        p.errors.iter().map(|e| (e.statement_id.as_deref(), e.code)).collect::<Vec<_>>(),
        vec![(Some("bad"), "type-mismatch")],
        "{:?}",
        p.errors
    );

    // Completing `badObj` while starting `openTag` mid-enum: both finished problems show now,
    // and `openTag`'s unfinished `"gr` enum stays held.
    let p = s.push(" })\nopenTag = Tag(\"y\", \"gr", false, &lib);
    assert_eq!(
        p.errors.iter().map(|e| (e.statement_id.as_deref(), e.code)).collect::<Vec<_>>(),
        vec![(Some("bad"), "type-mismatch"), (Some("badObj"), "missing-required")],
        "{:?}",
        p.errors
    );

    // Completing `openTag` with a valid enum keeps only the two real problems.
    let p = s.push("een\")\n", true, &lib);
    assert_eq!(
        p.errors.iter().map(|e| (e.statement_id.as_deref(), e.code)).collect::<Vec<_>>(),
        vec![(Some("bad"), "type-mismatch"), (Some("badObj"), "missing-required")],
        "{:?}",
        p.errors
    );

    // 2. A finished statement referencing a value in the open statement holds its check until
    //    that open statement finishes.
    let mut s = Stream::new();
    let p = s.push("root = Stack([Tag(\"x\", tone)])\ntone = \"gr", false, &lib);
    assert!(p.errors.is_empty(), "ref to open statement should wait: {:?}", p.errors);
    let p = s.push("een\"\n", true, &lib);
    assert!(p.errors.is_empty(), "{:?}", p.errors);
}

#[test]
fn static_actions_share_subtrees_without_affecting_state_or_schema() {
    let lib = Arc::new(library());

    // Static built-in action props fold to `Value::Plan` so their enclosing subtree stays static
    // and `Runtime::tree()` reuses the same `Arc<Element>` across evaluations.
    let prog = r#"root = Stack([btn, Metric("Count", $n)])
btn = Button("Go", Action([@ToAssistant("hi"), @Set($n, $n + 1)]))
$n = 1
$bad_state = @ToAssistant("ignored")
$bad_list = [@Set($n, 2)]"#;
    let parsed = parse(prog, &lib);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    assert_eq!(parsed.state["$bad_state"], Value::Null, "actions in state defaults stay null");
    assert_eq!(parsed.state["$bad_list"], Value::List(vec![Value::Null]));

    let mut rt = Runtime::new(lib.clone());
    rt.set_program(parsed, Reply::Ended);
    let (t1, e1) = rt.tree();
    assert!(e1.is_empty(), "{e1:?}");
    rt.write("$n", Value::Num(2.0));
    let (t2, e2) = rt.tree();
    assert!(e2.is_empty(), "{e2:?}");
    let Value::List(c1) = &t1.unwrap().props["children"] else { panic!() };
    let Value::List(c2) = &t2.unwrap().props["children"] else { panic!() };
    let (Value::Element(b1), Value::Element(b2)) = (&c1[0], &c2[0]) else { panic!() };
    assert!(!b1.dynamic);
    assert!(Arc::ptr_eq(b1, b2), "static button subtree should be shared across evaluations");

    // A static action in a non-action prop matches a dynamic action during parse-time schema checks.
    let p_static = parse(r#"root = Stack([Metric(@ToAssistant("hi"), 1)])"#, &lib);
    let p_dynamic = parse("root = Stack([Metric(@ToAssistant($x), 1)])\n$x = \"hi\"", &lib);
    assert_eq!(p_static.errors.len(), p_dynamic.errors.len(), "{:?} vs {:?}", p_static.errors, p_dynamic.errors);
}
