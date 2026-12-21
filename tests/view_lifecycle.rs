//! Headless GPUI tests for Phase 1 `OpenUiView` lifecycle APIs, legacy action objects,
//! custom functions, framing markers, state/error callbacks, and query retry/refresh.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gpui::{App, AppContext as _, Task, TestAppContext};
use openui_gpui::{
    Element, KeptState, Library, Map, OpenUiView, Problem, Props, Registry, Reply, SavedRead, ToolError, Tools, Value,
};
use serde_json::json;

fn state(json: serde_json::Value) -> Map {
    let Value::Map(state) = Value::from_json(&json) else { panic!() };
    state
}

struct MockTools {
    fail_second: Rc<RefCell<bool>>,
    calls: Arc<AtomicUsize>,
}

impl Tools for MockTools {
    fn call(&self, tool: &str, _args: &Value, _cx: &mut App) -> Task<Result<Value, ToolError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        match tool {
            "ok_tool" => Task::ready(Ok(Value::from_json(&json!({ "v": 10 })))),
            "flaky_tool" => {
                if *self.fail_second.borrow() {
                    Task::ready(Err(ToolError::Failed("temp error".into())))
                } else {
                    Task::ready(Ok(Value::from_json(&json!({ "v": 20 }))))
                }
            }
            _ => Task::ready(Err(ToolError::NotFound { tools: vec!["ok_tool".into(), "flaky_tool".into()] })),
        }
    }
}

#[test]
fn legacy_action_objects_lower_to_plans() {
    let make_el = |action: serde_json::Value| Element {
        name: "Button".into(),
        props: Map::from_iter([("action".into(), Value::from_json(&action))]),
        statement: None,
        partial: false,
        dynamic: false,
    };

    let el_url = make_el(json!({ "type": "open_url", "url": "https://example.com" }));
    let plan = Props::of(&el_url).plan("action").unwrap();
    assert_eq!(plan.steps.len(), 1);
    assert!(matches!(&plan.steps[0], openui_gpui_lang::Step::OpenUrl { url } if url == "https://example.com"));

    let el_ctx = make_el(json!({ "type": "continue_conversation", "context": { "id": 7 } }));
    let plan = Props::of(&el_ctx).plan("action").unwrap();
    assert!(matches!(&plan.steps[0], openui_gpui::lang::Step::ToAssistant { context: Some(_), .. }));

    let el_custom = make_el(json!({ "type": "copy_text", "params": { "text": "hello" } }));
    let plan = Props::of(&el_custom).plan("action").unwrap();
    assert!(matches!(
        &plan.steps[0],
        openui_gpui::lang::Step::Custom { name, params }
        if name == "copy_text" && params.get("text") == Some(&Value::Str("hello".into()))
    ));
}

#[gpui::test]
fn view_state_error_callbacks_and_retry_refresh(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let state_updates = Rc::new(RefCell::new(Vec::<KeptState>::new()));
    let error_updates = Rc::new(RefCell::new(Vec::<Vec<String>>::new()));
    let fail_second = Rc::new(RefCell::new(true));
    let calls = Arc::new(AtomicUsize::new(0));

    let su = state_updates.clone();
    let eu = error_updates.clone();
    let initial = KeptState { state: state(json!({ "$tab": "saved" })), ..KeptState::default() };

    let view = cx.new(|cx| {
        let mut view = OpenUiView::new(cx)
            .with_tools(MockTools { fail_second: fail_second.clone(), calls: calls.clone() })
            .on_state_change(move |kept, _| su.borrow_mut().push(kept.clone()))
            .on_error(move |probs: &[Problem], _| {
                eu.borrow_mut().push(probs.iter().map(|p| p.code.to_string()).collect());
            });
        view.restore(initial, cx);
        view
    });

    // Initial state does not fire on_state_change.
    assert!(state_updates.borrow().is_empty());

    let src = r#"root = Stack([TextContent($tab), TextContent(q1.v + ""), TextContent(q2.v + "")])
$tab = "default"
q1 = Query("ok_tool", {}, {v: 0})
q2 = Query("flaky_tool", {}, {v: 0})"#;

    cx.update(|cx| {
        view.update(cx, |v, cx| v.set_source(src, Reply::Ended, cx));
    });
    cx.run_until_parked();

    // Restored state wins over the declared default. Only q1's result was reported, with the
    // restored state and no declared defaults.
    assert_eq!(cx.update(|cx| view.read(cx).kept().state), state(json!({ "$tab": "saved" })));
    assert!(state_updates.borrow().iter().all(|k| k.state == state(json!({ "$tab": "saved" }))));
    assert_eq!(
        state_updates.borrow().last().map(|k| k.saved.keys().cloned().collect::<Vec<_>>()),
        Some(vec!["q1".into()])
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    // q2 failed -> on_error fired with tool-error.
    assert!(error_updates.borrow().last().is_some_and(|e| e == &vec!["tool-error".to_string()]));
    assert!(!cx.update(|cx| view.read(cx).is_query_loading()));

    // Fix flaky_tool and call retry() -> only q2 refetches (calls goes 2 -> 3), errors clear.
    *fail_second.borrow_mut() = false;
    cx.update(|cx| view.update(cx, |v, cx| v.retry(cx)));
    cx.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert_eq!(error_updates.borrow().last(), Some(&Vec::<String>::new()));

    // Both reads are kept; refresh() refetches both (calls goes 3 -> 5).
    assert_eq!(cx.update(|cx| view.read(cx).kept().saved.len()), 2);
    cx.update(|cx| view.update(cx, |v, cx| v.refresh(cx)));
    cx.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 5);

    // restore() updates state and saved reads without firing on_state_change.
    let reported = state_updates.borrow().len();
    let saved = [("q1".to_string(), SavedRead { args: Value::Null, at_ms: 42, value: Value::Num(1.0).into() })];
    let restored = KeptState { state: state(json!({ "$tab": "restored" })), saved: saved.into_iter().collect() };
    cx.update(|cx| view.update(cx, |v, cx| v.restore(restored, cx)));
    assert_eq!(state_updates.borrow().len(), reported);
    assert_eq!(
        cx.update(|cx| view.read(cx).runtime().store().get("$tab").cloned()),
        Some(Value::Str("restored".into()))
    );
}

#[gpui::test]
fn view_framed_messages_and_custom_functions_survive_reset(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let lib = Arc::new(
        Library::builder()
            .root("Stack")
            .component_with("Stack", |c| c.required_param("children", json!({ "type": "array" })))
            .component_with("TextContent", |c| c.required_param("text", json!({ "type": "string" })))
            .function("Shout", |f| {
                f.required_param("s", json!({ "type": "string" }))
                    .returns(json!({ "type": "string" }))
                    .run(|args| Ok(Value::Str(args.get("s").and_then(Value::as_str).unwrap_or("").to_uppercase())))
            })
            .build(),
    );

    let view = cx.new(|cx| OpenUiView::with_library(lib.clone(), Registry::standard(), cx));

    // Stream a framed message split across chunks, including context state and end marker.
    let chunks = [
        "]]>openui:content?library=custom%401\n",
        "root = Stack([TextContent(@Shout($msg))])\n",
        "$msg = \"default\"\n",
        "]]>openui:context\n",
        "[{\"$msg\":\"hello\"}]\n",
        "]]>openui:end",
    ];
    for ch in chunks {
        cx.update(|cx| view.update(cx, |v, cx| v.push_chunk(ch, cx)));
    }
    cx.update(|cx| view.update(cx, |v, cx| v.finish(cx)));
    cx.run_until_parked();

    let text_val = cx.update(|cx| {
        let (tree, problems) = view.read(cx).runtime().tree();
        assert!(problems.is_empty(), "{problems:?}");
        let Value::List(children) = &tree.unwrap().props["children"] else { panic!() };
        let Value::Element(t) = &children[0] else { panic!() };
        t.props["text"].clone()
    });
    assert_eq!(text_val, Value::Str("HELLO".into()));

    // After reset(), registered custom function still works.
    cx.update(|cx| {
        view.update(cx, |v, cx| {
            v.reset(cx);
            v.set_source("root = Stack([TextContent(@Shout(\"world\"))])", Reply::Ended, cx);
        });
    });
    let text_val2 = cx.update(|cx| {
        let (tree, problems) = view.read(cx).runtime().tree();
        assert!(problems.is_empty(), "{problems:?}");
        let Value::List(children) = &tree.unwrap().props["children"] else { panic!() };
        let Value::Element(t) = &children[0] else { panic!() };
        t.props["text"].clone()
    });
    assert_eq!(text_val2, Value::Str("WORLD".into()));
}

#[gpui::test]
fn framed_marker_split_over_small_chunks(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let view = cx.new(OpenUiView::new);
    let src = "]]>openui:content\nroot = Stack([TextContent($msg)])\n$msg = \"default\"\n]]>openui:context\n[{\"$msg\":\"hello\"}]\n]]>openui:end";
    let chars: Vec<char> = src.chars().collect();
    for chunk in chars.chunks(3) {
        let chunk: String = chunk.iter().collect();
        cx.update(|cx| view.update(cx, |v, cx| v.push_chunk(&chunk, cx)));
    }
    cx.update(|cx| view.update(cx, |v, cx| v.finish(cx)));
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| view.read(cx).kept().state), state(json!({ "$msg": "hello" })));
}

#[gpui::test]
fn kept_state_leaves_out_passwords(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let updates = Rc::new(RefCell::new(Vec::<KeptState>::new()));
    let seen = updates.clone();
    let view = cx.new(|cx| {
        let mut view = OpenUiView::new(cx).on_state_change(move |kept, _| seen.borrow_mut().push(kept.clone()));
        let state = state(json!({ "$pw": "hunter2", "$copy": "hunter2", "$name": "bob" }));
        view.restore(KeptState { state, ..KeptState::default() }, cx);
        view
    });
    let src = "root = Stack([Input(\"pw\", \"\", \"password\", null, $pw), TextContent($name)])\n$pw = \"\"\n$copy = \"\"\n$name = \"\"";
    cx.update(|cx| view.update(cx, |v, cx| v.set_source(src, Reply::Ended, cx)));
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| view.read(cx).kept().state), state(json!({ "$name": "bob" })));
    assert!(updates.borrow().iter().all(|s| !format!("{s:?}").contains("hunter2")));
}

/// Answers every tool with the args it was asked with.
struct EchoTools;

impl Tools for EchoTools {
    fn call(&self, _tool: &str, args: &Value, _cx: &mut App) -> Task<Result<Value, ToolError>> {
        Task::ready(Ok(args.clone()))
    }
}

#[gpui::test]
fn kept_reads_leave_out_a_password_the_query_was_given(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let updates = Rc::new(RefCell::new(Vec::<KeptState>::new()));
    let seen = updates.clone();
    let view = cx.new(|cx| {
        let mut view = OpenUiView::new(cx)
            .with_tools(EchoTools)
            .on_state_change(move |kept, _| seen.borrow_mut().push(kept.clone()));
        let state = state(json!({ "$pw": "hunter2", "$user": "bob" }));
        view.restore(KeptState { state, ..KeptState::default() }, cx);
        view
    });
    let src = "root = Stack([Input(\"pw\", \"\", \"password\", null, $pw), TextContent(\"\" + login.user)])\n$pw = \"\"\n$user = \"\"\nlogin = Query(\"sign_in\", {user: $user, password: $pw}, {user: \"\"})";
    cx.update(|cx| view.update(cx, |v, cx| v.set_source(src, Reply::Ended, cx)));
    cx.run_until_parked();
    let kept = cx.update(|cx| view.read(cx).kept());
    assert!(!kept.saved.contains_key("login"));
    assert!(!updates.borrow().is_empty());
    assert!(updates.borrow().iter().all(|k| !format!("{k:?}").contains("hunter2")));
}

#[gpui::test]
fn restoring_state_on_an_ended_page_asks_its_queries_again(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let view = cx.new(|cx| OpenUiView::new(cx).with_tools(EchoTools));
    let src = "root = Stack([TextContent(\"\" + q.f)])\n$f = \"default\"\nq = Query(\"echo\", {f: $f}, {f: \"none\"})";
    cx.update(|cx| view.update(cx, |v, cx| v.set_source(src, Reply::Ended, cx)));
    cx.run_until_parked();
    let kept = KeptState { state: state(json!({ "$f": "restored" })), ..KeptState::default() };
    cx.update(|cx| view.update(cx, |v, cx| v.restore(kept, cx)));
    cx.run_until_parked();
    let read = cx.update(|cx| view.read(cx).kept().saved["q"].clone());
    assert_eq!(*read.value, Value::from_json(&json!({ "f": "restored" })));
    // Stored with the page, so on a clock a later session can read: Unix milliseconds.
    assert!(read.at_ms > 1_600_000_000_000);
}
#[derive(Default, Clone)]
struct RecordingEcho(Rc<RefCell<Vec<String>>>);
impl Tools for RecordingEcho {
    fn call(&self, tool: &str, args: &Value, _cx: &mut App) -> Task<Result<Value, ToolError>> {
        self.0.borrow_mut().push(tool.to_owned());
        Task::ready(Ok(args.clone()))
    }
}

#[gpui::test]
fn replacing_ended_source_with_framed_reply_only_runs_new_queries(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let tools = RecordingEcho::default();
    let view = cx.new(|cx| OpenUiView::new(cx).with_tools(tools.clone()));
    let old = "root = Stack([TextContent(\"\" + q.f)])\n$f = \"default\"\nq = Query(\"old\", {f: $f}, {f: \"none\"})";
    let new = "]]>openui:content\nroot = Stack([TextContent(\"\" + other.f)])\n$f = \"default\"\nother = Query(\"new\", {f: $f}, {f: \"none\"})\n]]>openui:context\n[{\"$f\":\"restored\"}]\n]]>openui:end";
    cx.update(|cx| view.update(cx, |v, cx| v.set_source(old, Reply::Ended, cx)));
    cx.run_until_parked();
    cx.update(|cx| view.update(cx, |v, cx| v.set_source(new, Reply::Ended, cx)));
    cx.run_until_parked();
    assert_eq!(&*tools.0.borrow(), &["old", "new"]);
}

/// Leaves a previous answer on screen when the person replaces the password.
struct RejectChangedPassword;

impl Tools for RejectChangedPassword {
    fn call(&self, _: &str, args: &Value, _: &mut App) -> Task<Result<Value, ToolError>> {
        let result = if args == &Value::from_json(&json!({"password": "prefix-new"})) {
            Err(ToolError::Failed("try again".into()))
        } else {
            Ok(args.clone())
        };
        Task::ready(result)
    }
}

#[gpui::test]
fn private_reads_are_never_kept_while_changing_passwords(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let view = cx.new(|cx| {
        let mut view = OpenUiView::new(cx).with_tools(RejectChangedPassword);
        view.restore(KeptState { state: state(json!({"$pw":"old"})), ..KeptState::default() }, cx);
        view
    });
    let src = r#"root = Stack([Input("pw", "", "password", null, $pw), TextContent("" + login.password), TextContent("" + public.user)])
$pw = ""
passwordArg = "prefix-" + $pw
login = Query("sign_in", {password: passwordArg}, {})
lookup = Query("lookup", {key: login.password}, {})
public = Query("public", {user: "bob"}, {})"#;
    cx.update(|cx| view.update(cx, |v, cx| v.set_source(src, Reply::Ended, cx)));
    cx.run_until_parked();
    let check = |v: &OpenUiView| {
        let kept = v.kept();
        assert_eq!(kept.saved.keys().map(String::as_str).collect::<Vec<_>>(), ["public"]);
        assert_eq!(*kept.saved["public"].value, Value::from_json(&json!({"user":"bob"})));
        // The redaction never alters the live cache or the timestamp of the visible read.
        assert!(v.runtime().read_at("login").is_some());
    };
    cx.update(|cx| {
        view.update(cx, |v, cx| {
            check(v);
            v.restore(KeptState { state: state(json!({"$pw":"new"})), ..KeptState::default() }, cx);
            assert!(v.is_query_loading());
            check(v);
        })
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let view = view.read(cx);
        assert_eq!(view.runtime().query_status("login"), (false, true));
        check(view);
    });
}
