//! A streaming OpenAI-compatible Chat Completions client: which endpoint and key to use, and a
//! worker thread that reads the server-sent events and hands each piece of text to the UI.
//!
//! The request is a blocking `ureq` call on its own thread rather than an async client on GPUI's
//! executor: GPUI has no HTTP client of its own, the async clients bring a second runtime
//! (tokio) with them, and one reply at a time needs no more than a thread.

use std::io::{BufRead, BufReader};
use std::time::Duration;

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use serde_json::{Value, json};

pub const GATEWAY_URL: &str = "https://api.thesys.dev/v1";
/// The Gateway's free model, the default in OpenUI's own examples.
pub const GATEWAY_MODEL: &str = "google/gemini-3.6-flash-free";
const OPENAI_URL: &str = "https://api.openai.com/v1";
const OPENAI_MODEL: &str = "gpt-5-mini";

/// Built-in data tools installed on every chat view (`examples/common::all_tools`, loaded from
/// `fixtures/*.tools.json`). Appended to both `SYSTEM_PROMPT` and `GATEWAY_SYSTEM_PROMPT`.
const TOOLS_PROMPT: &str = "\
## Available Data Tools

Use `Query(\"tool_name\", {}, {defaults})` when the user asks about any of the data below. \
The defaults render while streaming and the tool fills in live data once the reply finishes. \
Derive KPIs and filtered/sorted views with `@Count`, `@Filter`, `@Sort`, `@Sum`, `@Each` and \
array plucking (e.g. `runs.rows.agent`). Use `Query` only for these tools; for any other topic, \
write the data inline.

- `list_runs()` -> `{ rows: [{ id: string, agent: string, status: \"running\" | \"passed\" | \"failed\", tokens: number, minutes: number, started: string }] }` — recent coding-agent runs
- `token_usage()` -> `{ rows: [{ hour: string, input: number, output: number }] }` — hourly input and output tokens
- `get_service_stats()` -> `{ open: number, openDelta: string, p95: string, errorRate: string, deploys: number }` — current service health metrics
- `list_tickets()` -> `{ rows: [{ id: string, subject: string, customer: string, priority: number, priorityLabel: string, status: \"open\" | \"waiting\", ageHours: number }] }` — open and waiting support tickets
- `get_daily_traffic()` -> `{ rows: [{ day: string, views: number, visitors: number }] }` — daily page views and visitors
- `get_traffic_sources()` -> `{ rows: [{ source: string, visits: number }] }` — visits by acquisition channel
- `get_top_pages()` -> `{ rows: [{ path: string, views: number }] }` — most viewed pages";

/// Where replies come from, read from the environment.
#[derive(Clone)]
pub struct Endpoint {
    pub base_url: String,
    /// Sent as a bearer token; never logged or shown.
    key: Option<String>,
    pub model: String,
    pub prompt: Prompt,
}

/// Which system message teaches the model OpenUI Lang.
#[derive(Clone, Copy, PartialEq)]
pub enum Prompt {
    /// The whole prompt ([`openui_gpui::SYSTEM_PROMPT`]): any OpenAI-compatible endpoint.
    Full,
    /// The Gateway's config block ([`openui_gpui::GATEWAY_SYSTEM_PROMPT`]): the Gateway writes the
    /// prompt and corrects the reply against the library as it streams.
    Gateway,
}

impl Endpoint {
    /// `THESYS_API_KEY` picks OpenUI Gateway; otherwise `OPENAI_API_KEY` and/or `OPENAI_BASE_URL`
    /// pick any OpenAI-compatible endpoint (a local server may need no key). `OPENUI_MODEL`
    /// overrides the model, `OPENUI_PROMPT=full` sends the whole prompt to the Gateway too.
    /// `None`: nothing is configured.
    pub fn from_env() -> Option<Endpoint> {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let model = var("OPENUI_MODEL");
        let (base_url, key, default_model) = if let Some(key) = var("THESYS_API_KEY") {
            (GATEWAY_URL.to_string(), Some(key), GATEWAY_MODEL)
        } else if let Some(base) = var("OPENAI_BASE_URL") {
            (base, var("OPENAI_API_KEY"), OPENAI_MODEL)
        } else {
            (OPENAI_URL.to_string(), Some(var("OPENAI_API_KEY")?), OPENAI_MODEL)
        };
        let base_url = base_url.trim_end_matches('/').to_string();
        let gateway = base_url == GATEWAY_URL && var("OPENUI_PROMPT").as_deref() != Some("full");
        Some(Endpoint {
            base_url,
            key,
            model: model.unwrap_or_else(|| default_model.to_string()),
            prompt: if gateway { Prompt::Gateway } else { Prompt::Full },
        })
    }

    /// The endpoint's host, to show where replies come from.
    pub fn host(&self) -> &str {
        let rest = self.base_url.split_once("://").map_or(self.base_url.as_str(), |(_, rest)| rest);
        rest.split('/').next().unwrap_or(rest)
    }

    fn system_prompt(&self) -> String {
        let base = match self.prompt {
            Prompt::Full => openui_gpui::SYSTEM_PROMPT,
            Prompt::Gateway => openui_gpui::GATEWAY_SYSTEM_PROMPT,
        };
        format!("{base}\n\n{TOOLS_PROMPT}")
    }
}

#[derive(Clone, Copy)]
pub enum Role {
    User,
    Assistant,
}

/// What the worker sends back while a reply streams.
pub enum Delta {
    Text(String),
    /// The reply ended; `cut_off` when the model hit its token limit.
    Done {
        cut_off: bool,
    },
    Failed(String),
}

/// Starts a reply to `history` on a worker thread. Dropping the receiver stops it: the next
/// piece fails to send and the thread closes the connection.
pub fn stream_reply(endpoint: &Endpoint, history: Vec<(Role, String)>) -> UnboundedReceiver<Delta> {
    let (tx, rx) = unbounded();
    let endpoint = endpoint.clone();
    std::thread::spawn(move || {
        let end = match request(&endpoint, &history, &tx) {
            Ok(Some(cut_off)) => Delta::Done { cut_off },
            Ok(None) => return,
            Err(message) => Delta::Failed(message),
        };
        tx.unbounded_send(end).ok();
    });
    rx
}

/// Runs the request, sending text as it arrives. `Ok(None)`: the UI stopped listening.
fn request(
    endpoint: &Endpoint,
    history: &[(Role, String)],
    tx: &UnboundedSender<Delta>,
) -> Result<Option<bool>, String> {
    let mut messages = vec![json!({ "role": "system", "content": endpoint.system_prompt() })];
    messages.extend(history.iter().map(|(role, content)| {
        let role = match role {
            Role::User => "user",
            Role::Assistant => "assistant",
        };
        json!({ "role": role, "content": content })
    }));
    let body = json!({ "model": endpoint.model, "messages": messages, "stream": true });

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(120)))
        .timeout_global(Some(Duration::from_secs(600)))
        .build()
        .into();
    let mut call = agent
        .post(format!("{}/chat/completions", endpoint.base_url))
        .header("Accept", "text/event-stream")
        .content_type("application/json");
    if let Some(key) = &endpoint.key {
        call = call.header("Authorization", format!("Bearer {key}"));
    }
    // ureq's errors name the host and the failure, never the request's headers.
    let response = call.send(body.to_string()).map_err(|e| format!("Couldn't reach {}: {e}", endpoint.host()))?;
    let status = response.status();
    let mut body = response.into_body();
    if !status.is_success() {
        let text = body.read_to_string().unwrap_or_default();
        return Err(format!("{} answered {status}: {}", endpoint.host(), error_message(&text)));
    }

    // Either a `finish_reason` or `[DONE]` ends a reply: some OpenAI-compatible servers send only
    // the first, and nothing after it carries text. A stream that stops before either is a
    // dropped connection, not a finished reply.
    let mut cut_off = None;
    for line in BufReader::new(body.into_reader()).lines() {
        let line = line.map_err(|e| format!("The reply broke off: {e}"))?;
        // Server-sent events: `data: <json>` lines; comments, ids and blank lines carry nothing.
        let Some(data) = line.strip_prefix("data:").map(str::trim) else { continue };
        if data == "[DONE]" {
            cut_off = Some(false);
            break;
        }
        let Ok(event) = serde_json::from_str::<Value>(data) else { continue };
        if event.get("error").is_some() {
            return Err(error_message(data));
        }
        let choice = &event["choices"][0];
        if let Some(text) = choice["delta"]["content"].as_str().filter(|t| !t.is_empty())
            && tx.unbounded_send(Delta::Text(text.to_string())).is_err()
        {
            return Ok(None);
        }
        if let Some(reason) = choice["finish_reason"].as_str() {
            cut_off = Some(reason == "length");
            break;
        }
    }
    match cut_off {
        Some(cut_off) => Ok(Some(cut_off)),
        None => Err(format!("{} closed the connection before the reply finished.", endpoint.host())),
    }
}

/// The readable part of an error body: OpenAI's `{"error": {"message": …}}`, else the start of
/// the text.
fn error_message(body: &str) -> String {
    let json: Option<Value> = serde_json::from_str(body).ok();
    let message = json.as_ref().and_then(|j| {
        let error = &j["error"];
        error["message"].as_str().or(error.as_str()).or(j["message"].as_str()).map(str::to_string)
    });
    message.unwrap_or_else(|| {
        let text = body.trim();
        if text.is_empty() { "no details".to_string() } else { text.chars().take(300).collect() }
    })
}
