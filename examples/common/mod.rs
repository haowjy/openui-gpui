//! Shared by the examples and tests: the fixtures in `fixtures/`, and mock tools that answer
//! their queries offline.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{App, Task};
use openui_gpui::{ToolError, Tools, Value};

/// A recorded reply: `fixtures/<name>.oui`, with the answers its tools give in
/// `fixtures/<name>.tools.json` (`{ "tool_name": result, … }`) when it has queries.
#[derive(Clone)]
pub struct Fixture {
    pub name: String,
    pub source: String,
    pub tools: MockTools,
}

/// `fixtures/` at the repository root (this module is also built from `snapshot/`).
pub fn fixtures_dir() -> PathBuf {
    repo_root().join("fixtures")
}

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .find(|dir| dir.join("fixtures").is_dir())
        .expect("run from the openui-gpui repository")
        .to_path_buf()
}

/// Every fixture, sorted by name.
pub fn fixtures() -> Vec<Fixture> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(fixtures_dir())
        .expect("fixtures/ exists")
        .map(|e| e.expect("readable fixtures/").path())
        .filter(|p| p.extension().is_some_and(|e| e == "oui"))
        .collect();
    paths.sort();
    paths.iter().map(|p| load(p)).collect()
}

/// A fixture by path or by name (`dashboard`).
pub fn fixture(name_or_path: &str) -> Fixture {
    let path = Path::new(name_or_path);
    if path.extension().is_some_and(|e| e == "oui") {
        load(path)
    } else {
        load(&fixtures_dir().join(format!("{name_or_path}.oui")))
    }
}

fn load(path: &Path) -> Fixture {
    let source = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let answers = load_tools(&path.with_extension("tools.json"));
    Fixture {
        name: path.file_stem().unwrap().to_string_lossy().into_owned(),
        source,
        tools: MockTools { answers, latency: Duration::ZERO },
    }
}

fn load_tools(path: &Path) -> BTreeMap<String, Value> {
    let Ok(text) = std::fs::read_to_string(path) else { return BTreeMap::new() };
    tool_answers(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

pub fn tool_answers(text: &str) -> serde_json::Result<BTreeMap<String, Value>> {
    let json: serde_json::Value = serde_json::from_str(text)?;
    Ok(json.as_object().map(|o| o.iter().map(|(k, v)| (k.clone(), Value::from_json(v))).collect()).unwrap_or_default())
}

/// Every `fixtures/*.tools.json` merged into one mock tool set, for examples not tied to one fixture.
pub fn all_tools() -> MockTools {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(fixtures_dir())
        .expect("fixtures/ exists")
        .map(|e| e.expect("readable fixtures/").path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(".tools.json")))
        .collect();
    paths.sort();
    let mut answers = BTreeMap::new();
    for path in &paths {
        answers.extend(load_tools(path));
    }
    MockTools { answers, latency: Duration::ZERO }
}

/// Answers each tool with a canned result after `latency`.
#[derive(Clone)]
pub struct MockTools {
    pub answers: BTreeMap<String, Value>,
    pub latency: Duration,
}

impl Tools for MockTools {
    fn call(&self, tool: &str, _args: &Value, cx: &mut App) -> Task<Result<Value, ToolError>> {
        let answer = match self.answers.get(tool) {
            Some(v) => Ok(v.clone()),
            None => Err(ToolError::NotFound { tools: self.answers.keys().cloned().collect() }),
        };
        if self.latency.is_zero() {
            return Task::ready(answer);
        }
        let latency = self.latency;
        cx.spawn(async move |cx| {
            cx.background_executor().timer(latency).await;
            answer
        })
    }
}

/// `source` cut into chunks of 4–12 bytes on char boundaries, as a model's tokens arrive.
pub fn chunks(source: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0usize;
    while start < source.len() {
        // A fixed pseudo-random pattern, so replays are identical.
        let len = 4 + (i * 7 + 3) % 9;
        let mut end = (start + len).min(source.len());
        while !source.is_char_boundary(end) {
            end += 1;
        }
        out.push(&source[start..end]);
        start = end;
        i += 1;
    }
    out
}

/// The byte offset `percent`% into `source`, on a char boundary.
pub fn prefix_len(source: &str, percent: u32) -> usize {
    let mut at = source.len() * percent.min(100) as usize / 100;
    while !source.is_char_boundary(at) {
        at += 1;
    }
    at
}

/// Fetches remote images (`Image`, `ImageBlock`, `ImageGallery` URLs): GPUI ships only a client
/// that refuses every request, so a host installs one (`App::set_http_client`). Each request
/// blocks a thread of its own, which is plenty for a demo's handful of images.
#[cfg(not(target_family = "wasm"))]
pub struct UreqClient;

#[cfg(not(target_family = "wasm"))]
impl http_client::HttpClient for UreqClient {
    fn user_agent(&self) -> Option<&http_client::http::HeaderValue> {
        None
    }

    fn proxy(&self) -> Option<&http_client::Url> {
        None
    }

    fn send(
        &self,
        req: http_client::http::Request<http_client::AsyncBody>,
    ) -> futures::future::BoxFuture<'static, anyhow::Result<http_client::Response<http_client::AsyncBody>>> {
        let uri = req.uri().to_string();
        let (tx, rx) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<_> {
                let mut response = ureq::get(&uri).call()?;
                let status = response.status();
                let bytes = response.body_mut().with_config().limit(32 << 20).read_to_vec()?;
                Ok(http_client::Response::builder()
                    .status(status.as_u16())
                    .body(http_client::AsyncBody::from(bytes))?)
            })();
            tx.send(result).ok();
        });
        Box::pin(async move { rx.await? })
    }
}
