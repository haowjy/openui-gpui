//! The running page beyond the upstream cases: saved values, stale answers and refresh timing.

use std::sync::Arc;

use openui_gpui_lang::library::Library;
use openui_gpui_lang::parse;
use openui_gpui_lang::runtime::{Effect, Reply, Runtime, SavedRead};
use openui_gpui_lang::value::{Element, Map, Value};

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
    let tree: Element = tree.unwrap();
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
