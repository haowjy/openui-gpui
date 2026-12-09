//! OpenUI's conformance fixtures (spec/fixtures/1.0, vendored with its licence; the rules are in
//! its README): level 1 (program cases, streamed and whole) and the validation cases.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use openui_gpui_lang::eval::{Eval, Host};
use openui_gpui_lang::library::Library;
use openui_gpui_lang::parse::{Parsed, parse};
use openui_gpui_lang::value::{Map, Step, Value};
use openui_gpui_lang::{merge, rules, stream::Stream};
use serde_json::{Value as J, json};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/openui-1.0")
}

fn library() -> Library {
    Library::from_text(&std::fs::read_to_string(root().join("library.json")).unwrap()).unwrap()
}

/// The page at stream end: state at its defaults, no query back yet.
struct End<'a> {
    parsed: &'a Parsed,
    lib: &'a Library,
}

impl Host for End<'_> {
    fn state(&self, name: &str) -> Value {
        self.parsed.state.get(name).cloned().unwrap_or(Value::Null)
    }
    fn result(&self, name: &str) -> Value {
        if let Some(q) = self.parsed.queries.iter().find(|q| q.id == name) {
            return match &q.defaults {
                Some(d) => Eval::new(self.lib, self).eval(d, false),
                None => Value::Null,
            };
        }
        if self.parsed.mutations.iter().any(|m| m.id == name) {
            let mut m = Map::new();
            m.insert("status".into(), Value::Str("idle".into()));
            m.insert("data".into(), Value::Null);
            m.insert("error".into(), Value::Null);
            return Value::Map(m);
        }
        Value::Null
    }
    fn function(&self, name: &str, args: &Map) -> Result<Value, String> {
        match name {
            "Upper" => Ok(Value::Str(match args.get("text") {
                Some(Value::Str(s)) => s.to_uppercase(),
                _ => String::new(),
            })),
            _ => Err("unknown".into()),
        }
    }
}

fn summarize(v: &Value, ev: &Eval, lib: &Library) -> J {
    match v {
        Value::List(items) => J::Array(items.iter().map(|i| summarize(i, ev, lib)).collect()),
        Value::Map(m) => J::Object(m.iter().map(|(k, v)| (k.clone(), summarize(v, ev, lib))).collect()),
        Value::Element(el) => {
            let props: serde_json::Map<String, J> = el
                .props
                .iter()
                .map(|(k, v)| (k.clone(), summarize(v, ev, lib)))
                .filter(|(_, v)| !v.is_null())
                .collect();
            json!({ "type": el.name, "props": props })
        }
        Value::Plan(plan) => {
            let actions: Vec<J> = plan
                .steps
                .iter()
                .map(|s| match s {
                    Step::ToAssistant { message, context: None } => json!({"action": "ToAssistant", "args": [message]}),
                    Step::ToAssistant { message, context: Some(c) } => {
                        json!({"action": "ToAssistant", "args": [message, summarize(c, ev, lib)]})
                    }
                    Step::OpenUrl { url } => json!({"action": "OpenUrl", "args": [url]}),
                    Step::Set { target, value } => {
                        json!({"action": "Set", "args": [target, summarize(&ev.eval(value, false), ev, lib)]})
                    }
                    Step::Reset { targets } => json!({"action": "Reset", "args": targets}),
                    Step::Run { statement, .. } => json!({"action": "Run", "args": [statement]}),
                    Step::Custom { name, params } => {
                        let keys: Vec<String> = lib
                            .action(name)
                            .map(|a| a.params.iter().map(|p| p.name.clone()).collect())
                            .unwrap_or_else(|| params.keys().cloned().collect());
                        let args: Vec<J> =
                            keys.iter().map(|k| params.get(k).map_or(J::Null, |v| summarize(v, ev, lib))).collect();
                        json!({"action": name, "args": args})
                    }
                })
                .collect();
            json!({ "actions": actions })
        }
        Value::Bind(t) => json!({ "$binding": t }),
        other => other.to_json(),
    }
}

/// The canonical result (README: `root`, `errors`, `unresolved`, `orphans`, `incomplete`, `state`).
fn result(parsed: &Parsed, lib: &Library) -> serde_json::Map<String, J> {
    let host = End { parsed, lib };
    let ev = Eval::new(lib, &host);
    let tree = ev.root(parsed);
    let root = tree.map_or(J::Null, |t| summarize(&Value::Element(Box::new(t)), &ev, lib));
    let errors: Vec<J> = parsed
        .errors
        .iter()
        .chain(ev.problems.borrow().iter())
        .map(|p| json!({"code": p.code, "statementId": p.statement_id}))
        .collect();
    let error_objects: Vec<J> =
        parsed.errors.iter().chain(ev.problems.borrow().iter()).map(|p| serde_json::to_value(p).unwrap()).collect();
    let mut out = serde_json::Map::new();
    out.insert("root".into(), root);
    out.insert("errors".into(), J::Array(errors));
    out.insert("errorObjects".into(), J::Array(error_objects));
    out.insert("unresolved".into(), json!(parsed.unresolved));
    out.insert("orphans".into(), json!(parsed.orphans));
    out.insert("incomplete".into(), J::Bool(parsed.incomplete));
    out.insert("state".into(), Value::Map(parsed.state.clone()).to_json());
    out
}

/// Each expected entry claims an actual one agreeing on the keys it lists.
fn claims(expected: &[J], actual: &[J]) -> bool {
    let mut pool: Vec<&J> = actual.iter().collect();
    let mut wanted: Vec<&J> = expected.iter().collect();
    wanted.sort_by_key(|e| std::cmp::Reverse(e.as_object().map_or(0, |o| o.len())));
    wanted.iter().all(|e| {
        let fields = e.as_object().unwrap();
        match pool
            .iter()
            .position(|a| fields.iter().all(|(k, v)| a.get(k).filter(|x| !x.is_null()).unwrap_or(&J::Null) == v))
        {
            Some(i) => {
                pool.remove(i);
                true
            }
            None => false,
        }
    })
}

fn as_set(v: &J) -> BTreeSet<String> {
    v.as_array().map(|a| a.iter().map(|x| x.to_string()).collect()).unwrap_or_default()
}

fn compare(expected: &J, actual: &serde_json::Map<String, J>, statements: Option<Vec<String>>) -> Vec<String> {
    let mut diffs = Vec::new();
    let e = expected.as_object().unwrap();
    let get = |k: &str| actual.get(k).cloned().unwrap_or(J::Null);
    let mut diff = |k: &str, ok: bool, got: J| {
        if !ok {
            diffs.push(format!("{k}: expected {}, got {}", e.get(k).unwrap_or(&J::Null), got));
        }
    };
    diff("root", e.get("root").unwrap_or(&J::Null) == &get("root"), get("root"));
    let want = e["errors"].as_array().cloned().unwrap_or_default();
    let got = get("errors").as_array().cloned().unwrap_or_default();
    diff("errors", want.len() == got.len() && claims(&want, &got), get("errors"));
    diff("unresolved", as_set(&e["unresolved"]) == as_set(&get("unresolved")), get("unresolved"));
    diff("orphans", as_set(&e["orphans"]) == as_set(&get("orphans")), get("orphans"));
    diff("incomplete", e["incomplete"] == get("incomplete"), get("incomplete"));
    if let Some(s) = e.get("state") {
        diff("state", *s == get("state"), get("state"));
    }
    if let Some(s) = e.get("statements") {
        let got = json!(statements.clone().unwrap_or_default());
        diff("statements", *s == got, got);
    }
    if let Some(objs) = e.get("errorObjects") {
        let got = get("errorObjects").as_array().cloned().unwrap_or_default();
        diff("errorObjects", claims(objs.as_array().unwrap(), &got), get("errorObjects"));
    }
    diffs
}

fn read(dir: &Path, name: &str) -> Option<String> {
    std::fs::read_to_string(dir.join(name)).ok()
}

fn run_case(dir: &Path, lib: &Library) -> Vec<String> {
    if let Some(v) = read(dir, "validation.json") {
        let cases: J = serde_json::from_str(&v).unwrap();
        let mut diffs = Vec::new();
        for (i, c) in cases["cases"].as_array().unwrap().iter().enumerate() {
            let rules = rules::parse(&Value::from_json(&c["rules"]));
            let error = rules::check(&Value::from_json(&c["value"]), &rules);
            if error.is_none() != c["valid"].as_bool().unwrap() {
                diffs.push(format!("case {i} {} {}: got {error:?}", c["rules"], c["value"]));
            }
        }
        return diffs;
    }
    let expected: J = serde_json::from_str(&read(dir, "expected.json").unwrap()).unwrap();
    if let Some(chunks) = read(dir, "chunks.json") {
        let chunks: Vec<String> = serde_json::from_str(&chunks).unwrap();
        let mut stream = Stream::new();
        let mut last = Parsed::default();
        for (i, c) in chunks.iter().enumerate() {
            last = stream.push(c, i + 1 == chunks.len(), lib);
        }
        let mut diffs: Vec<String> =
            compare(&expected, &result(&last, lib), None).into_iter().map(|d| format!("streamed {d}")).collect();
        let batch = parse(&chunks.concat(), lib);
        diffs.extend(compare(&expected, &result(&batch, lib), None).into_iter().map(|d| format!("batch {d}")));
        return diffs;
    }
    let input = read(dir, "input.oui").unwrap();
    match read(dir, "patch.oui") {
        None if dir.to_string_lossy().contains("-roundtrip-") => {
            // The tree written back as text parses to the same tree.
            let parsed = parse(&input, lib);
            let mut diffs = compare(&expected, &result(&parsed, lib), None);
            let host = End { parsed: &parsed, lib };
            let tree = Eval::new(lib, &host).root(&parsed).expect("a tree");
            let text = openui_gpui_lang::serialize::program(&tree, &Map::new(), lib);
            let again = result(&parse(&text, lib), lib);
            if again["root"] != expected["root"] {
                diffs.push(format!("roundtrip: {text:?} parses to {}", again["root"]));
            }
            diffs
        }
        None => compare(&expected, &result(&parse(&input, lib), lib), None),
        Some(patch) => {
            let merged = merge::merge(&input, &patch);
            let head = regex::Regex::new(r"^(\$?\w+)\s*=").unwrap();
            let statements = merged
                .split('\n')
                .filter_map(|l| {
                    let m = head.captures(l)?;
                    (!l[m.get(0).unwrap().end()..].starts_with('=')).then(|| m[1].to_string())
                })
                .collect();
            compare(&expected, &result(&parse(&merged, lib), lib), Some(statements))
        }
    }
}

#[test]
fn level_one() {
    let lib = library();
    let mut failures = Vec::new();
    let mut count = 0;
    let mut areas: Vec<_> = std::fs::read_dir(root()).unwrap().flatten().filter(|e| e.path().is_dir()).collect();
    areas.sort_by_key(|e| e.path());
    for area in areas {
        let mut cases: Vec<_> =
            std::fs::read_dir(area.path()).unwrap().flatten().filter(|e| e.path().is_dir()).collect();
        cases.sort_by_key(|e| e.path());
        for case in cases {
            count += 1;
            let diffs = run_case(&case.path(), &lib);
            if !diffs.is_empty() {
                let id = case.path().strip_prefix(root()).unwrap().display().to_string();
                failures.push(format!("{id}\n  {}", diffs.join("\n  ")));
            }
        }
    }
    eprintln!("{count} cases");
    assert!(count >= 59, "only {count} cases found");
    assert!(failures.is_empty(), "{} of {count} cases fail:\n{}", failures.len(), failures.join("\n"));
}

/// Streaming equals parsing (spec §4): every fixture program, cut at every character into two
/// chunks, and fed a character at a time, ends equal to a whole parse.
#[test]
fn any_split_equals_whole() {
    let lib = library();
    let mut inputs = Vec::new();
    for area in std::fs::read_dir(root()).unwrap().flatten().filter(|e| e.path().is_dir()) {
        for case in std::fs::read_dir(area.path()).unwrap().flatten() {
            if let Some(text) = read(&case.path(), "input.oui") {
                inputs.push((case.path(), text));
            } else if let Some(chunks) = read(&case.path(), "chunks.json") {
                let chunks: Vec<String> = serde_json::from_str(&chunks).unwrap();
                inputs.push((case.path(), chunks.concat()));
            }
        }
    }
    let mut failures = Vec::new();
    for (path, text) in &inputs {
        let whole = result(&parse(text, &lib), &lib);
        let cuts: Vec<usize> = text.char_indices().map(|(i, _)| i).chain([text.len()]).collect();
        for &at in &cuts {
            let mut s = Stream::new();
            s.push(&text[..at], false, &lib);
            let got = result(&s.push(&text[at..], true, &lib), &lib);
            if got != whole {
                failures.push(format!("{} cut at {at}", path.display()));
                break;
            }
        }
        let mut s = Stream::new();
        let mut last = Parsed::default();
        let chars: Vec<char> = text.chars().collect();
        for (i, c) in chars.iter().enumerate() {
            last = s.push(&c.to_string(), i + 1 == chars.len(), &lib);
            // Every frame is evaluated, as a page draws it.
            result(&last, &lib);
        }
        if result(&last, &lib) != whole {
            failures.push(format!("{} a character at a time", path.display()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
