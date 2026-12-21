//! Libraries built in Rust: what the builder writes into the spec, and what the runtime calls.

use std::sync::Arc;

use openui_gpui_lang::library::ComponentGroup;
use openui_gpui_lang::problem::Source;
use openui_gpui_lang::runtime::{Reply, Runtime};
use openui_gpui_lang::value::Value;
use openui_gpui_lang::{Library, PromptOptions, parse};
use serde_json::json;

fn test_library() -> Library {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/openui-1.0/library.json");
    Library::from_text(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// The Gateway's library, read back from its config block.
fn gateway_library(lib: &Library) -> serde_json::Value {
    let config = lib.gateway_config(&PromptOptions::default(), None);
    let config: serde_json::Value = serde_json::from_str(config.strip_prefix("]]>openui:config\n").unwrap()).unwrap();
    config["chatLibrary"].clone()
}

/// An extended library changes the spec, so the parser, the prompt and the Gateway all see the
/// same components, functions and actions.
#[test]
fn extending_a_library_changes_what_every_reader_sees() {
    let lib = test_library()
        .extend()
        .remove_component("Tag")
        .component_with("Gauge", |c| {
            c.description("A dial").required_param("value", json!({ "type": "number" })).bindable_param(
                "target",
                json!({ "type": "number" }),
                false,
            )
        })
        .group(ComponentGroup { name: "Core".into(), components: vec!["Gauge".into()], notes: vec![] })
        .function("Slugify", |f| {
            f.description("A URL slug")
                .required_param("text", json!({ "type": "string" }))
                .returns(json!({ "type": "string" }))
        })
        .action("CopyText", |a| a.description("Copies text").required_param("text", json!({ "type": "string" })))
        .build();

    assert!(lib.component("Tag").is_none());
    assert!(lib.component("Gauge").unwrap().params[1].bindable);
    assert!(lib.function("Slugify").is_some() && lib.action("CopyText").is_some());

    let prompt = lib.prompt(&PromptOptions::default());
    assert!(!prompt.contains("Tag("));
    assert!(prompt.contains("### Core\nGauge(value: number, target?: $binding<number>) — A dial"), "{prompt}");
    assert!(prompt.contains("@Slugify(text: string) -> string — A URL slug"));
    assert!(prompt.contains("- @CopyText(text: string) — Copies text"));

    let gateway = gateway_library(&lib);
    let defs = &gateway["schema"]["$defs"];
    assert!(defs.get("Tag").is_none() && gateway["schema"]["properties"].get("Tag").is_none());
    assert_eq!(defs["Gauge"]["required"], json!(["value"]));
    assert!(gateway["schema"]["functions"].get("Slugify").is_some());
    assert!(gateway["schema"]["actions"].get("CopyText").is_some());
    assert!(gateway.get("components").is_none(), "the Gateway builds its own prompt entries");
}

#[test]
fn library_functions_run_from_their_definition_and_report_errors() {
    let lib = Arc::new(
        test_library()
            .extend()
            .function("Double", |f| {
                f.required_param("n", json!({ "type": "number" })).returns(json!({ "type": "number" })).run(|args| {
                    match args.get("n") {
                        Some(Value::Num(n)) => Ok(Value::Num(n * 2.0)),
                        _ => Err("expected number".into()),
                    }
                })
            })
            .function("Fail", |f| f.returns(json!({ "type": "string" })).run(|_| Err("boom".into())))
            .build(),
    );
    // A library extended again keeps its implementations.
    let lib = Arc::new(lib.extend().remove_component("Tag").build());
    let mut rt = Runtime::new(lib.clone());
    rt.set_program(
        parse(r#"root = Stack([Metric("Doubled", @Double(21)), Metric("Broken", @Fail())])"#, &lib),
        Reply::Ended,
    );
    let (tree, problems) = rt.tree_and_problems();
    let Value::List(children) = &tree.unwrap().props["children"] else { panic!() };
    let values: Vec<_> = children
        .iter()
        .map(|c| match c {
            Value::Element(e) => e.props["value"].clone(),
            _ => Value::Null,
        })
        .collect();
    assert_eq!(values, [Value::Num(42.0), Value::Null]);
    assert!(problems.iter().any(|p| p.source == Source::Runtime && p.message.contains("boom")), "{problems:?}");
}
