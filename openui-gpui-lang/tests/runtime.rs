//! The running page beyond the upstream cases: saved values, stale answers and refresh timing.

use std::sync::Arc;

use openui_gpui_lang::library::Library;
use openui_gpui_lang::message::KeptState;
use openui_gpui_lang::problem::Source;
use openui_gpui_lang::runtime::{Effect, Reply, Runtime, SavedRead, ToolError};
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
    // Failed fetches are some tests' subject; anything else is a broken program.
    assert!(problems.iter().all(|p| p.source == Source::Query), "{problems:?}");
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

fn json(j: serde_json::Value) -> Value {
    Value::from_json(&j)
}

/// The `value` prop of each child of the root `Stack`.
fn metrics(rt: &Runtime) -> Vec<Value> {
    let (tree, _) = rt.tree();
    let Value::List(children) = &tree.unwrap().props["children"] else { panic!() };
    children
        .iter()
        .map(|c| match c {
            Value::Element(e) => e.props["value"].clone(),
            _ => Value::Null,
        })
        .collect()
}

/// Each fetch's id and statement.
fn asked(fx: &[Effect]) -> Vec<(u64, String)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Fetch { id, statement, .. } => Some((*id, statement.clone())),
            _ => None,
        })
        .collect()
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
    let saved = [(
        "runs".to_string(),
        SavedRead { args: Value::Null, at_ms: 1, value: rows(&["failed", "failed", "done"]).into() },
    )];
    rt.restore(KeptState { state: Map::new(), saved: saved.into_iter().collect() });
    let fx = rt.set_program(parse(PROGRAM, &lib), Reply::Ended);
    assert_eq!(stat(&rt), Value::Num(2.0), "saved values before the fetch");
    let (id, _) = fetches(&fx)[0].clone();
    assert_eq!(rt.read_at("runs"), Some(1), "as of the saved read");
    rt.deliver(id, Ok(rows(&["failed"])), 1000);
    assert_eq!(stat(&rt), Value::Num(1.0), "live values once they come");
    assert_eq!(*rt.saved()["runs"].value, rows(&["failed"]));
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

#[test]
fn queries_asking_the_same_share_one_fetch() {
    let lib = Arc::new(library());
    let prog = r#"root = Stack([Metric("A", q1.v), Metric("B", q2.v)])
q1 = Query("fetch_a", {b: 2, a: 1}, {v: 0})
q2 = Query("fetch_a", {a: 1, b: 2}, {v: 0})"#;
    let mut rt = Runtime::new(lib.clone());
    let fs = asked(&rt.set_program(parse(prog, &lib), Reply::Ended));
    assert_eq!(fs.len(), 1, "{fs:?}");
    assert!(rt.query_status("q1").0 && rt.query_status("q2").0);
    rt.deliver(fs[0].0, Ok(json(serde_json::json!({ "v": 7 }))), 100);
    assert_eq!(metrics(&rt), [Value::Num(7.0), Value::Num(7.0)]);
    assert!(!rt.queries_loading());
}

#[test]
fn a_reader_is_loading_while_the_query_it_reads_fetches() {
    let lib = Arc::new(library());
    let prog = r#"root = Stack([Metric("C", q3.v)])
q1 = Query("fetch_a", {}, {v: 0})
q3 = Query("fetch_c", {parent: q1.v}, {v: 0})"#;
    let mut rt = Runtime::new(lib.clone());
    let fs = asked(&rt.set_program(parse(prog, &lib), Reply::Ended));
    assert_eq!(fs.iter().map(|f| f.1.as_str()).collect::<Vec<_>>(), ["q1"]);
    assert!(rt.query_status("q3").0, "waits on q1, which is fetching");
    let fs = asked(&rt.deliver(fs[0].0, Ok(json(serde_json::json!({ "v": 7 }))), 100));
    assert_eq!(fs.iter().map(|f| f.1.as_str()).collect::<Vec<_>>(), ["q3"]);
}

/// A query whose tool is `null` never fetches, so a query reading it isn't loading, whichever
/// statement comes first.
#[test]
fn a_reader_of_a_query_that_never_fetches_is_not_loading() {
    let lib = Arc::new(library());
    let a = r#"a = Query($t, {}, {id: null})"#;
    let b = r#"b = Query("details", {id: a.id}, {rows: []})"#;
    for prog in [format!("root = Stack([])\n$t = null\n{a}\n{b}"), format!("root = Stack([])\n$t = null\n{b}\n{a}")] {
        let mut rt = Runtime::new(lib.clone());
        let fs = asked(&rt.set_program(parse(&prog, &lib), Reply::Ended));
        assert!(fs.is_empty(), "{fs:?}");
        assert!(!rt.queries_loading(), "{prog}");
        assert_eq!(rt.query_status("b"), (false, false), "{prog}");
    }
}

#[test]
fn retry_failed_fetches_only_the_failed_queries() {
    let lib = Arc::new(library());
    let prog = r#"root = Stack([Metric("A", q1.v), Metric("D", q4.v)])
q1 = Query("fetch_a", {}, {v: 0})
q4 = Query("fetch_d", {}, {v: 0})"#;
    let mut rt = Runtime::new(lib.clone());
    let fs = asked(&rt.set_program(parse(prog, &lib), Reply::Ended));
    rt.deliver(fs[0].0, Ok(json(serde_json::json!({ "v": 1 }))), 10);
    rt.deliver(fs[1].0, Err(ToolError::Failed("timeout".into())), 10);
    assert_eq!(rt.query_status("q4"), (false, true));
    let retry = asked(&rt.retry_failed());
    assert_eq!(retry.iter().map(|f| f.1.as_str()).collect::<Vec<_>>(), ["q4"]);
    assert_eq!(rt.query_status("q4"), (true, false), "the failure clears while it retries");
    rt.deliver(retry[0].0, Ok(json(serde_json::json!({ "v": 4 }))), 20);
    assert!(rt.problems().is_empty());
    assert_eq!(metrics(&rt), [Value::Num(1.0), Value::Num(4.0)]);
}

/// A failed fetch for new args leaves the old answer on the query that asked, but never answers
/// another query asking the new args.
#[test]
fn a_failed_fetch_never_answers_with_the_previous_args() {
    let lib = Arc::new(library());
    let one = r#"root = Stack([Metric("A", q1.v), Metric("B", q2.v)])
$a = 1
q1 = Query("fetch_a", {x: $a}, {v: 0})"#;
    let mut rt = Runtime::new(lib.clone());
    let fs = asked(&rt.set_program(parse(one, &lib), Reply::Ended));
    rt.deliver(fs[0].0, Ok(json(serde_json::json!({ "v": 111 }))), 10);
    let fs = asked(&rt.write("$a", Value::Num(2.0)));
    rt.deliver(fs[0].0, Err(ToolError::Failed("down".into())), 20);
    let two = format!("{one}\nq2 = Query(\"fetch_a\", {{x: 2}}, {{v: 0}})");
    rt.set_program(parse(&two, &lib), Reply::Ended);
    assert_eq!(metrics(&rt), [Value::Num(111.0), Value::Num(0.0)]);
    assert_eq!(rt.query_status("q2"), (false, true), "q2 shares the failure");
}

#[test]
fn reactive_assignment_transform_evaluates_with_dollar_value() {
    let lib = Arc::new(library());
    let prog = r#"root = Stack([Input("price", "Price", $cents = $value * 100), Metric("Cents", $cents)])
$cents = 500"#;
    let mut rt = Runtime::new(lib.clone());
    rt.set_program(parse(prog, &lib), Reply::Ended);

    let (tree, problems) = rt.tree();
    assert!(problems.is_empty(), "{problems:?}");
    let Value::List(children) = &tree.unwrap().props["children"] else { panic!() };
    let Value::Element(input) = &children[0] else { panic!() };
    let Value::Bind(binding) = input.props["value"].clone() else { panic!("{:?}", input.props["value"]) };
    assert!(binding.target == "$cents" && binding.transform.is_some(), "{binding:?}");

    // Write raw value 12 -> $cents becomes 1200.
    let fx = rt.write_binding(&binding, Value::Num(12.0));
    assert!(fx.contains(&Effect::Redraw));
    assert_eq!(rt.store().get("$cents"), Some(&Value::Num(1200.0)));

    let (tree, _) = rt.tree();
    let Value::List(children) = &tree.unwrap().props["children"] else { panic!() };
    let Value::Element(metric) = &children[1] else { panic!() };
    assert_eq!(metric.props["value"], Value::Num(1200.0));
}

#[test]
fn mutation_errors_appear_in_problems_and_clear_on_retry() {
    let lib = Arc::new(library());
    let prog = r#"root = Stack([btn, Metric("Status", save.status)])
save = Mutation("save_item", {name: "x"})
btn = Button("Save", @Run(save))"#;
    let mut rt = Runtime::new(lib.clone());
    rt.set_program(parse(prog, &lib), Reply::Ended);

    let (tree, _) = rt.tree();
    let Value::List(children) = &tree.unwrap().props["children"] else { panic!() };
    let Value::Element(btn) = &children[0] else { panic!() };
    let Value::Plan(plan) = &btn.props["action"] else { panic!() };

    let fx = rt.act("Save", None, Some(plan));
    let fs = asked(&fx);
    assert_eq!(fs.len(), 1);
    let id = fs[0].0;

    rt.deliver(id, Err(ToolError::Failed("permission denied".into())), 100);
    let (_, problems) = rt.tree();
    assert!(problems.iter().any(|p| p.source == Source::Mutation && p.message == "permission denied"), "{problems:?}");

    // Re-running clears the problem immediately while loading and stays clear on success.
    let fx2 = rt.act("Save", None, Some(plan));
    let id2 = asked(&fx2)[0].0;
    assert!(rt.problems().iter().all(|p| p.source != Source::Mutation));
    rt.deliver(id2, Ok(Value::Bool(true)), 200);
    assert!(rt.problems().is_empty());
}

#[test]
fn concurrent_mutations_keep_independent_continuation_chains() {
    let lib = Arc::new(library());
    let prog = r#"root = Stack([b1, b2])
$a = 0
$b = 0
m1 = Mutation("op1", {})
m2 = Mutation("op2", {})
b1 = Button("One", Action([@Run(m1), @Set($a, 1)]))
b2 = Button("Two", Action([@Run(m2), @Set($b, 2)]))"#;
    let mut rt = Runtime::new(lib.clone());
    rt.set_program(parse(prog, &lib), Reply::Ended);

    let (tree, _) = rt.tree();
    let Value::List(children) = &tree.unwrap().props["children"] else { panic!() };
    let Value::Element(b1) = &children[0] else { panic!() };
    let Value::Element(b2) = &children[1] else { panic!() };
    let Value::Plan(p1) = &b1.props["action"] else { panic!() };
    let Value::Plan(p2) = &b2.props["action"] else { panic!() };

    let id1 = asked(&rt.act("One", None, Some(p1)))[0].0;
    let id2 = asked(&rt.act("Two", None, Some(p2)))[0].0;
    assert_ne!(id1, id2);

    // Deliver m2 first, then m1: both continuation steps run cleanly without clobbering.
    rt.deliver(id2, Ok(Value::Null), 10);
    assert_eq!(rt.store().get("$b"), Some(&Value::Num(2.0)));
    assert_eq!(rt.store().get("$a"), Some(&Value::Num(0.0)));

    rt.deliver(id1, Ok(Value::Null), 20);
    assert_eq!(rt.store().get("$a"), Some(&Value::Num(1.0)));
    assert_eq!(rt.store().get("$b"), Some(&Value::Num(2.0)));
}

#[test]
fn hydrated_defaults_stay_pristine_and_never_overwrite() {
    let lib = Arc::new(library());
    let mut rt = Runtime::new(lib);

    // A hydrated default is stored as pristine: not a change the person made.
    assert!(rt.hydrate_default(None, "Input", "email", Value::Str("a@b.com".into())));
    assert_eq!(rt.field(None, "email"), Value::Str("a@b.com".into()));
    assert!(rt.store().changed().is_empty(), "hydrated default stays pristine");

    // Re-hydrating does not overwrite existing value.
    assert!(!rt.hydrate_default(None, "Input", "email", Value::Str("other@b.com".into())));
    assert_eq!(rt.field(None, "email"), Value::Str("a@b.com".into()));

    // A user edit marks it changed.
    rt.set_field(None, "Input", "email", Value::Str("user@b.com".into()));
    assert!(rt.store().changed().contains_key("email"));

    // Hydrating into a named form preserves user edits in that form.
    assert!(rt.hydrate_default(Some("f1"), "Select", "role", Value::Str("eng".into())));
    assert!(rt.store().changed().get("f1").is_none(), "named form with only defaults stays pristine");
    rt.set_field(Some("f1"), "Input", "name", Value::Str("Alice".into()));
    assert!(rt.store().changed().contains_key("f1"));
    assert!(!rt.hydrate_default(Some("f1"), "Input", "name", Value::Str("Default".into())));
    assert_eq!(rt.field(Some("f1"), "name"), Value::Str("Alice".into()));
}

#[test]
fn huge_refresh_does_not_overflow_unix_deadline() {
    let lib = Arc::new(library());
    let mut rt = Runtime::new(lib.clone());
    let program = PROGRAM.replace(", 5)", ", 1e30)");
    let first = fetches(&rt.set_program(parse(&program, &lib), Reply::Ended));
    let fx = rt.deliver(first[0].0, Ok(rows(&["failed"])), 1_800_000_000_000);
    assert!(!fx.iter().any(|effect| matches!(effect, Effect::Wake { .. })));
}

#[test]
fn protected_query_read_stays_private_when_shared_and_after_source_replacement() {
    let lib = Arc::new(library());
    let mut rt = Runtime::new(lib.clone());
    let program = format!("{PROGRAM}\nalias = Query(\"runs\", {{filter: \"all\"}}, {{rows: []}})");
    let fetch = fetches(&rt.set_program(parse(&program, &lib), Reply::Ended));
    assert_eq!(fetch.len(), 1);
    rt.protect_reads(|name| name == "$q");
    rt.deliver(fetch[0].0, Ok(rows(&["failed"])), 123);
    assert!(rt.saved().is_empty());
    assert_eq!(rt.read_at("alias"), Some(123));
    let new = r#"root = Stack([Metric("Failed", @Count(alias.rows))])
alias = Query("runs", {filter: "all"}, {rows: []})"#;
    assert!(fetches(&rt.set_program(parse(new, &lib), Reply::Ended)).is_empty());
    assert!(rt.saved().is_empty());
    assert_eq!(stat(&rt), Value::Num(1.));
}

#[test]
fn shared_query_deadline_waits_for_the_in_flight_fetch() {
    let lib = Arc::new(library());
    let mut rt = Runtime::new(lib.clone());
    let program = format!("{PROGRAM}\nalias = Query(\"runs\", {{filter: $q}}, {{rows: []}}, 5)");
    let fetch = fetches(&rt.set_program(parse(&program, &lib), Reply::Ended));
    assert_eq!(fetch.len(), 1);
    let now = 1_800_000_000_000;
    let due = now + 5_000;
    let wake = Effect::Wake { at_ms: due };
    assert!(rt.deliver(fetch[0].0, Ok(rows(&["done"])), now).contains(&wake));
    let refresh = fetches(&rt.refresh());
    assert_eq!(refresh.len(), 1);
    assert!(rt.tick(due).is_empty());
    let settled = due + 10;
    assert!(rt.deliver(refresh[0].0, Ok(rows(&["done"])), settled).contains(&wake));
    assert_eq!(fetches(&rt.tick(settled)).len(), 1);
}
