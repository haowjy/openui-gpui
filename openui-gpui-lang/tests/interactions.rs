//! OpenUI's level-2 conformance cases (`interactions.json`): clicks and typing replayed on a
//! running page; the host events, the final state and the tool calls compared.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use openui_gpui_lang::library::Library;
use openui_gpui_lang::parse::parse;
use openui_gpui_lang::runtime::{Effect, Event, Reply, Runtime, ToolError};
use openui_gpui_lang::value::{Element, Value};
use serde_json::{Value as J, json};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/openui-1.0")
}

/// The host: tools by name, the calls they got, the events the page sent.
#[derive(Default)]
struct Host {
    tools: HashMap<String, J>,
    calls: Vec<J>,
    events: Vec<Event>,
}

impl Host {
    /// Carries out effects; fetches answer at once.
    fn run(&mut self, rt: &mut Runtime, effects: Vec<Effect>) {
        let mut queue = effects;
        while !queue.is_empty() {
            let mut next = Vec::new();
            for e in queue {
                match e {
                    Effect::Fetch { id, tool, args, .. } => {
                        let answer = match self.tools.get(&tool) {
                            Some(r) => {
                                self.calls.push(json!({"tool": tool, "args": args.to_json()}));
                                Ok(Value::from_json(r))
                            }
                            None => Err(ToolError::NotFound { tools: self.tools.keys().cloned().collect() }),
                        };
                        next.extend(rt.deliver(id, answer, 0));
                    }
                    Effect::Event(ev) => self.events.push(ev),
                    Effect::Wake { .. } | Effect::Redraw => {}
                }
            }
            queue = next;
        }
    }
}

/// The element named `id` and the form around it.
fn find<'a>(el: &'a Element, id: &str, form: Option<String>) -> Option<(&'a Element, Option<String>)> {
    if el.statement.as_deref() == Some(id) {
        return Some((el, form));
    }
    let form = match (el.name.as_str(), el.props.get("name")) {
        ("Form", Some(Value::Str(n))) => Some(n.clone()),
        _ => form,
    };
    fn walk<'a>(v: &'a Value, id: &str, form: &Option<String>) -> Option<(&'a Element, Option<String>)> {
        match v {
            Value::Element(e) => find(e, id, form.clone()),
            Value::List(items) => items.iter().find_map(|i| walk(i, id, form)),
            _ => None,
        }
    }
    el.props.values().find_map(|v| walk(v, id, &form))
}

fn event_json(e: &Event) -> J {
    json!({
        "type": e.kind,
        "params": Value::Map(e.params.clone()).to_json(),
        "humanFriendlyMessage": e.message,
        "formState": e.form_state.to_json(),
        "formName": e.form_name,
    })
}

fn run(dir: &Path, lib: &Arc<Library>) -> Vec<String> {
    let program = std::fs::read_to_string(dir.join("input.oui")).unwrap();
    let case: J = serde_json::from_str(&std::fs::read_to_string(dir.join("interactions.json")).unwrap()).unwrap();
    let steps = case["interactions"].as_array().unwrap();
    let expected = &case["expected"];
    let mut host = Host::default();
    let mut rt = Runtime::new(lib.clone());
    // Tool steps before the first user step apply before the program mounts.
    let mut i = 0;
    while i < steps.len() && steps[i].get("tool").is_some() {
        host.tools.insert(steps[i]["tool"].as_str().unwrap().into(), steps[i]["result"].clone());
        i += 1;
    }
    let fx = rt.set_program(parse(&program, lib), Reply::Ended);
    host.run(&mut rt, fx);
    let mut diffs = Vec::new();
    for (k, s) in steps.iter().enumerate().skip(i) {
        if let Some(tool) = s.get("tool") {
            host.tools.insert(tool.as_str().unwrap().into(), s["result"].clone());
            continue;
        }
        let (id, text) = match s.get("type") {
            Some(t) => (t[0].as_str().unwrap().to_string(), Some(t[1].as_str().unwrap().to_string())),
            None => (s["click"].as_str().unwrap().to_string(), None),
        };
        let tree = rt.tree().0.expect("a tree");
        let Some((el, form)) = find(&tree, &id, None) else {
            diffs.push(format!("step {k}: nothing rendered for {id}"));
            break;
        };
        let el = el.clone();
        let fx = match text {
            Some(text) => match el.props.get("value") {
                Some(Value::Bind(target)) => rt.write(target, Value::Str(text)),
                _ => {
                    let name = el.props.get("name").and_then(Value::as_str).unwrap_or("").to_string();
                    rt.set_field(form.as_deref(), "input", &name, Value::Str(text))
                }
            },
            None => {
                let label = el.props.get("label").and_then(Value::as_str).unwrap_or("").to_string();
                let plan = match el.props.get("action") {
                    Some(Value::Plan(p)) => Some(p.clone()),
                    _ => None,
                };
                rt.act(&label, form.as_deref(), plan.as_ref())
            }
        };
        host.run(&mut rt, fx);
    }
    let want = expected["events"].as_array().cloned().unwrap_or_default();
    let got: Vec<J> = host.events.iter().map(event_json).collect();
    let ok = want.len() == got.len()
        && want
            .iter()
            .zip(&got)
            .all(|(w, g)| w.as_object().unwrap().iter().all(|(k, v)| g.get(k).unwrap_or(&J::Null) == v));
    if !ok {
        diffs.push(format!("events: expected {}, got {}", json!(want), json!(got)));
    }
    if let Some(state) = expected["state"].as_object() {
        for (k, v) in state {
            let got = rt.store().get(k).map_or(J::Null, Value::to_json);
            if &got != v {
                diffs.push(format!("state {k}: expected {v}, got {got}"));
            }
        }
    }
    if let Some(calls) = expected.get("toolCalls") {
        let mut collapsed: Vec<J> = Vec::new();
        for c in &host.calls {
            if collapsed.last() != Some(c) {
                collapsed.push(c.clone());
            }
        }
        if *calls != json!(collapsed) {
            diffs.push(format!("toolCalls: expected {calls}, got {}", json!(collapsed)));
        }
    }
    diffs
}

#[test]
fn level_two() {
    let lib = Arc::new(Library::from_text(&std::fs::read_to_string(root().join("library.json")).unwrap()).unwrap());
    let mut failures = Vec::new();
    let mut count = 0;
    for area in std::fs::read_dir(root()).unwrap().flatten().filter(|e| e.path().is_dir()) {
        for case in std::fs::read_dir(area.path()).unwrap().flatten() {
            if !case.path().join("interactions.json").exists() {
                continue;
            }
            count += 1;
            let diffs = run(&case.path(), &lib);
            if !diffs.is_empty() {
                failures.push(format!("{}\n  {}", case.path().display(), diffs.join("\n  ")));
            }
        }
    }
    assert_eq!(count, 12, "interaction cases found");
    assert!(failures.is_empty(), "{} of {count} fail:\n{}", failures.len(), failures.join("\n"));
}
