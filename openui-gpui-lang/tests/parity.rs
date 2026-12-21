//! Unit tests for Phase 1 parity features: validation rules, reactive assignment transforms,
//! custom library functions, mutation problems & concurrent continuations, cross-query dedup &
//! retry_failed, empty form normalization, merge_with_root, LibraryBuilder, and prompt generation.

use std::sync::Arc;

use openui_gpui_lang::library::ComponentGroup;
use openui_gpui_lang::problem::Source;
use openui_gpui_lang::runtime::{Effect, Reply, Runtime, ToolError};
use openui_gpui_lang::value::Value;
use openui_gpui_lang::{Library, PromptOptions, ToolSpec, merge_with_root, parse, rules};
use serde_json::json;

fn fetches(fx: &[Effect]) -> Vec<(u64, String, String, Value, bool)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Fetch { id, statement, tool, args, mutation } => {
                Some((*id, statement.clone(), tool.clone(), args.clone(), *mutation))
            }
            _ => None,
        })
        .collect()
}

fn test_library() -> Library {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/openui-1.0/library.json");
    Library::from_text(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn rules_date_range_required_and_non_numeric_and_fancy_regex() {
    let req = rules::parse(&Value::from_json(&json!({ "required": true })));
    assert!(rules::check(&Value::from_json(&json!([null, null])), &req).is_some());
    assert!(rules::check(&Value::from_json(&json!(["2026-12-08", null])), &req).is_some());
    assert!(rules::check(&Value::from_json(&json!([null, "2026-12-10"])), &req).is_some());
    assert!(rules::check(&Value::from_json(&json!(["2026-12-08", "2026-12-10"])), &req).is_none());
    assert!(rules::check(&Value::from_json(&json!(["chip1", "chip2"])), &req).is_none());

    // Non-numeric min/max/minLength/maxLength args are skipped (JS Number("abc") => NaN).
    let bad_bounds = rules::parse(&Value::from_json(&json!({
        "min": "abc",
        "max": "xyz",
        "minLength": "nope",
        "maxLength": "nope"
    })));
    assert!(rules::check(&Value::Num(-5.0), &bad_bounds).is_none());
    assert!(rules::check(&Value::Str("hi".into()), &bad_bounds).is_none());

    // Valid numeric string args still work.
    let str_bounds = rules::parse(&Value::from_json(&json!({ "min": "10", "maxLength": "3" })));
    assert!(rules::check(&Value::Num(5.0), &str_bounds).is_some());
    assert!(rules::check(&Value::Str("abcd".into()), &str_bounds).is_some());

    // JS-compatible lookaround and backreference regex patterns via fancy-regex fallback.
    let lookahead = rules::parse(&Value::from_json(&json!({ "pattern": "^(?=.*[A-Z])(?=.*\\d).{8,}$" })));
    assert!(rules::check(&Value::Str("Abcdef12".into()), &lookahead).is_none());
    assert!(rules::check(&Value::Str("abcdef12".into()), &lookahead).is_some());
    assert!(rules::check(&Value::Str("ABCDEFGH".into()), &lookahead).is_some());

    let backref = rules::parse(&Value::from_json(&json!({ "pattern": "^(\\w+)-\\1$" })));
    assert!(rules::check(&Value::Str("foo-foo".into()), &backref).is_none());
    assert!(rules::check(&Value::Str("foo-bar".into()), &backref).is_some());

    // Invalid regex syntax is skipped gracefully.
    let invalid_re = rules::parse(&Value::from_json(&json!({ "pattern": "[unclosed" })));
    assert!(rules::check(&Value::Str("anything".into()), &invalid_re).is_none());
}

#[test]
fn reactive_assignment_transform_evaluates_with_dollar_value() {
    let lib = Arc::new(test_library());
    let prog = r#"root = Stack([Input("price", "Price", $cents = $value * 100), Metric("Cents", $cents)])
$cents = 500"#;
    let mut rt = Runtime::new(lib.clone());
    rt.set_program(parse(prog, &lib), Reply::Ended);

    let (tree, problems) = rt.tree();
    assert!(problems.is_empty(), "{problems:?}");
    let Value::List(children) = &tree.unwrap().props["children"] else { panic!() };
    let Value::Element(input) = &children[0] else { panic!() };
    let binding = input.props["value"].clone();
    assert!(matches!(binding, Value::Assign { ref target, .. } if target == "$cents"), "{binding:?}");
    assert_eq!(binding.binding_target(), Some("$cents"));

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
fn custom_library_functions_run_and_report_errors() {
    let lib = Arc::new(
        test_library()
            .extend()
            .function("Double", |f| {
                f.description("Doubles a number")
                    .required_param("n", json!({ "type": "number" }))
                    .returns(json!({ "type": "number" }))
            })
            .function("Fail", |f| f.description("Always fails").returns(json!({ "type": "string" })))
            .build(),
    );

    let mut rt = Runtime::new(lib.clone())
        .with_function("Double", |args| {
            let n = match args.get("n") {
                Some(Value::Num(n)) => *n,
                _ => return Err("expected number".into()),
            };
            Ok(Value::Num(n * 2.0))
        })
        .with_function("Fail", |_| Err("boom".into()));

    let prog = r#"root = Stack([Metric("Doubled", @Double(21)), Metric("Broken", @Fail())])"#;
    rt.set_program(parse(prog, &lib), Reply::Ended);
    let (tree, problems) = rt.tree_and_problems();
    let Value::List(children) = &tree.unwrap().props["children"] else { panic!() };
    let Value::Element(m0) = &children[0] else { panic!() };
    let Value::Element(m1) = &children[1] else { panic!() };
    assert_eq!(m0.props["value"], Value::Num(42.0));
    assert_eq!(m1.props["value"], Value::Null);
    assert!(problems.iter().any(|p| p.source == Source::Runtime && p.message.contains("boom")), "{problems:?}");
}

#[test]
fn mutation_errors_appear_in_problems_and_clear_on_retry() {
    let lib = Arc::new(test_library());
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
    let fs = fetches(&fx);
    assert_eq!(fs.len(), 1);
    let id = fs[0].0;

    rt.deliver(id, Err(ToolError::Failed("permission denied".into())), 100);
    let (_, problems) = rt.tree_and_problems();
    assert!(problems.iter().any(|p| p.source == Source::Mutation && p.message == "permission denied"), "{problems:?}");

    // Re-running clears the problem immediately while loading and stays clear on success.
    let fx2 = rt.act("Save", None, Some(plan));
    let id2 = fetches(&fx2)[0].0;
    assert!(rt.problems().iter().all(|p| p.source != Source::Mutation));
    rt.deliver(id2, Ok(Value::Bool(true)), 200);
    assert!(rt.problems().is_empty());
}

#[test]
fn concurrent_mutations_keep_independent_continuation_chains() {
    let lib = Arc::new(test_library());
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

    let id1 = fetches(&rt.act("One", None, Some(p1)))[0].0;
    let id2 = fetches(&rt.act("Two", None, Some(p2)))[0].0;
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
fn cross_query_dedup_waiting_refetching_and_retry_failed() {
    let lib = Arc::new(test_library());
    // q1 and q2 have identical canonical args (different key order) -> deduplicated into 1 fetch.
    // q3 waits_for q1 -> reports loading while q1 is in flight.
    // q4 is an independent query that fails so we can verify retry_failed() retries only q4.
    let prog = r#"root = Stack([Metric("A", q1.v), Metric("B", q2.v), Metric("C", q3.v), Metric("D", q4.v)])
q1 = Query("fetch_a", {b: 2, a: 1}, {v: 0})
q2 = Query("fetch_a", {a: 1, b: 2}, {v: 0})
q3 = Query("fetch_c", {parent: q1.v}, {v: 0})
q4 = Query("fetch_d", {}, {v: 0})"#;

    let mut rt = Runtime::new(lib.clone());
    let fx = rt.set_program(parse(prog, &lib), Reply::Ended);
    let fs = fetches(&fx);
    // Only 2 fetches: one deduplicated fetch for (q1, q2), one for q4. q3 waits on q1.
    assert_eq!(fs.len(), 2, "{fs:?}");
    let fetch_a_id = fs.iter().find(|f| f.2 == "fetch_a").unwrap().0;
    let fetch_d_id = fs.iter().find(|f| f.2 == "fetch_d").unwrap().0;

    assert!(rt.query_status("q1").0);
    assert!(rt.query_status("q2").0);
    assert!(rt.query_status("q3").0, "dependent query waiting on upstream should report loading");
    assert!(rt.queries_loading());
    assert!(!rt.is_query_refetching("q1"), "initial load is not refetching");

    // Deliver fetch_a -> fans out to both q1 and q2, and kicks off q3.
    let fx_a = rt.deliver(fetch_a_id, Ok(Value::from_json(&json!({ "v": 7 }))), 100);
    let fs_a = fetches(&fx_a);
    assert_eq!(fs_a.len(), 1, "q3 should now fetch: {fs_a:?}");
    assert_eq!(fs_a[0].1, "q3");
    let fetch_c_id = fs_a[0].0;

    // Deliver q3 success and q4 failure.
    rt.deliver(fetch_c_id, Ok(Value::from_json(&json!({ "v": 99 }))), 150);
    rt.deliver(fetch_d_id, Err(ToolError::Failed("timeout".into())), 160);

    assert!(!rt.queries_loading());
    assert!(rt.query_status("q4").1);
    assert!(!rt.query_status("q1").1);

    // retry_failed refetches ONLY q4 (and marks it refetching since ever_fetched is true).
    let retry_fx = rt.retry_failed();
    let retry_fs = fetches(&retry_fx);
    assert_eq!(retry_fs.len(), 1, "{retry_fs:?}");
    assert_eq!(retry_fs[0].1, "q4");
    assert!(rt.is_query_refetching("q4"));
    assert!(!rt.is_query_refetching("q1"));

    rt.deliver(retry_fs[0].0, Ok(Value::from_json(&json!({ "v": 4 }))), 200);
    assert!(!rt.queries_loading());
    assert!(rt.problems().is_empty());

    let (tree, _) = rt.tree();
    let Value::List(children) = &tree.unwrap().props["children"] else { panic!() };
    let vals: Vec<Value> = children
        .iter()
        .map(|c| match c {
            Value::Element(e) => e.props["value"].clone(),
            _ => Value::Null,
        })
        .collect();
    assert_eq!(vals, vec![Value::Num(7.0), Value::Num(7.0), Value::Num(99.0), Value::Num(4.0)]);
}

#[test]
fn empty_form_name_normalizes_and_hydrate_default_preserves_pristine() {
    let lib = Arc::new(test_library());
    let mut rt = Runtime::new(lib);

    // Hydrate default on empty form name -> stored at top level as pristine.
    assert!(rt.hydrate_default(Some(""), "Input", "email", Value::Str("a@b.com".into())));
    assert_eq!(rt.field(None, "email"), Value::Str("a@b.com".into()));
    assert_eq!(rt.field(Some(""), "email"), Value::Str("a@b.com".into()));
    assert!(rt.store().changed().is_empty(), "hydrated default stays pristine");

    // Re-hydrating does not overwrite existing value.
    assert!(!rt.hydrate_default(None, "Input", "email", Value::Str("other@b.com".into())));
    assert_eq!(rt.field(None, "email"), Value::Str("a@b.com".into()));

    // User edit via set_field(Some(""), ...) writes to top-level and marks non-pristine.
    rt.set_field(Some(""), "Input", "email", Value::Str("user@b.com".into()));
    assert_eq!(rt.field(None, "email"), Value::Str("user@b.com".into()));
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
fn merge_with_custom_root_prunes_unreachable() {
    let existing = "main = Stack([a, b])\na = Text(\"A\")\nb = Text(\"B\")\n$keep = 1";
    let patch = "main = Stack([a])";
    let merged = merge_with_root(existing, patch, "main");
    assert!(merged.contains("main = Stack([a])"));
    assert!(merged.contains("a = Text(\"A\")"));
    assert!(!merged.contains("b = Text(\"B\")"), "b should be pruned: {merged}");
    assert!(merged.contains("$keep = 1"), "state stays");
}

#[test]
fn library_builder_and_prompt_generation() {
    let lib = Library::builder()
        .id("custom-ui")
        .version("1.0.0")
        .root("Page")
        .component_with("Page", |c| {
            c.description("Top-level container").required_param("children", json!({ "type": "array" }))
        })
        .component_with("SearchBox", |c| {
            c.description("Search input").required_param("name", json!({ "type": "string" })).bindable_param(
                "value",
                json!({ "type": "string" }),
                false,
            )
        })
        .group(ComponentGroup {
            name: "Core".into(),
            components: vec!["Page".into(), "SearchBox".into()],
            notes: vec!["- Prefer Page as root.".into()],
        })
        .function("Slugify", |f| {
            f.description("Converts text to a URL slug")
                .required_param("text", json!({ "type": "string" }))
                .returns(json!({ "type": "string" }))
        })
        .action("CopyText", |a| {
            a.description("Copies text to clipboard").required_param("text", json!({ "type": "string" }))
        })
        .build();

    assert!(lib.component("Page").is_some());
    assert!(lib.component("SearchBox").unwrap().params[1].bindable);
    assert!(lib.function("Slugify").is_some());
    assert!(lib.action("CopyText").is_some());

    // Extended library can remove components.
    let trimmed = lib.extend().remove_component("SearchBox").build();
    assert!(trimmed.component("SearchBox").is_none());

    // Local system prompt generation.
    let opts = PromptOptions {
        tools: vec![ToolSpec {
            name: "search_docs".into(),
            description: Some("Search documentation".into()),
            input_schema: Some(json!({
                "type": "object",
                "properties": { "q": { "type": "string" } },
                "required": ["q"]
            })),
            output_schema: Some(json!({
                "type": "object",
                "properties": { "hits": { "type": "array" } }
            })),
            ..ToolSpec::default()
        }],
        edit_mode: true,
        inline_mode: true,
        examples: vec!["root = Page([])".into()],
        additional_rules: vec!["Always stay concise.".into()],
        ..PromptOptions::default()
    };
    let prompt = lib.prompt(&opts);
    assert!(prompt.contains("root = Page(...)"));
    assert!(prompt.contains("### Core"));
    assert!(prompt.contains("SearchBox(name: string, value?: $binding<string>)"));
    assert!(prompt.contains("@Slugify(text: string) -> string"));
    assert!(prompt.contains("@CopyText(text: string)"));
    assert!(prompt.contains("## Available Tools"));
    assert!(prompt.contains("search_docs(q: string)"));
    assert!(prompt.contains("## Edit Mode"));
    assert!(prompt.contains("## Inline Mode"));
    assert!(prompt.contains("Always stay concise."));

    // Cloud Gateway config block generation.
    let cloud_prompt = lib.prompt(&PromptOptions {
        cloud: true,
        additional_rules: vec!["Rule A".into()],
        instructions: Some("Extra instructions".into()),
        ..PromptOptions::default()
    });
    assert!(cloud_prompt.starts_with("]]>openui:config\n"));
    let (header, rest) = cloud_prompt.split_once('\n').unwrap();
    assert_eq!(header, "]]>openui:config");
    let (json_line, extra) = rest.split_once('\n').unwrap();
    let parsed_cfg: serde_json::Value = serde_json::from_str(json_line).unwrap();
    assert_eq!(parsed_cfg["chatLibrary"]["root"], "Page");
    assert_eq!(parsed_cfg["systemPromptOptions"]["additionalRules"][0], "Rule A");
    assert_eq!(extra, "Extra instructions");
}

#[test]
fn query_reuse_skips_a_result_left_by_a_failed_refetch() {
    let lib = Arc::new(test_library());
    let one = r#"root = Stack([Metric("A", q1.v)])
$a = 1
q1 = Query("fetch_a", {x: $a}, {v: 0})"#;
    let mut rt = Runtime::new(lib.clone());
    let fs = fetches(&rt.set_program(parse(one, &lib), Reply::Ended));
    rt.deliver(fs[0].0, Ok(Value::from_json(&json!({ "v": 111 }))), 10);
    // q1 refetches for x: 2 and fails: its result still answers x: 1.
    let fs = fetches(&rt.write("$a", Value::Num(2.0)));
    assert_eq!(fs.len(), 1, "{fs:?}");
    rt.deliver(fs[0].0, Err(ToolError::Failed("down".into())), 20);
    // q2 asks for x: 2 and must fetch rather than copy q1's stale answer.
    let two = format!("{one}\nq2 = Query(\"fetch_a\", {{x: 2}}, {{v: 0}})");
    let fs = fetches(&rt.set_program(parse(&two, &lib), Reply::Ended));
    assert!(fs.iter().any(|f| f.1 == "q2"), "{fs:?}");
}
