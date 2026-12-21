//! Unit tests for Phase 1 parity features: validation rules, reactive assignment transforms,
//! custom library functions, mutation problems & concurrent continuations, cross-query dedup &
//! retry_failed, empty form normalization, merge_with_root, LibraryBuilder, and prompt generation.

use std::sync::Arc;

use openui_gpui_lang::problem::Source;
use openui_gpui_lang::runtime::{Effect, Reply, Runtime, ToolError};
use openui_gpui_lang::value::Value;
use openui_gpui_lang::{Library, merge_with_root, parse, rules};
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
