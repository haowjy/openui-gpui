//! The smallest app that streams OpenUI Lang into a window.
//!
//! `cargo run --example minimal`

use std::time::Duration;

use gpui::{App, AppContext, Task, TaskExt, Window, WindowOptions};
use gpui_component::Root;
use openui_gpui::{ActionEvent, OpenUiView, ToolError, Tools, Value};

/// A reply as a model would write it, split where a network stream might split it.
const REPLY: &[&str] = &[
    "root = Stack([title, stats, ask])\ntitle = CardHeader(\"Orders\", \"Today",
    " so far\")\nstats = Card([TextContent(\"Open orders\", \"small\"), TextContent(\"\" + ",
    "orders.open, \"large-heavy\")])\nask = Button(\"Explain the trend\", Action([@ToAssistant(",
    "\"Explain today's orders\")]))\norders = Query(\"count_orders\", {}, {open: 0})\n",
];

/// Answers the reply's `Query` statements.
struct MyTools;

impl Tools for MyTools {
    fn call(&self, tool: &str, _args: &Value, _cx: &mut App) -> Task<Result<Value, ToolError>> {
        Task::ready(match tool {
            "count_orders" => Ok(Value::from_json(&serde_json::json!({ "open": 42 }))),
            _ => Err(ToolError::NotFound { tools: vec!["count_orders".into()] }),
        })
    }
}

fn main() {
    gpui_platform::application().with_assets(openui_gpui::Assets).run(|cx: &mut App| {
        gpui_component::init(cx);
        cx.open_window(WindowOptions::default(), |window: &mut Window, cx: &mut App| {
            let view = cx.new(|cx| OpenUiView::new(cx).with_tools(MyTools));

            // Actions on the page reach the host as events.
            cx.subscribe(&view, |_, event: &ActionEvent, _| {
                println!("{}: {}", event.kind, event.message);
            })
            .detach();

            // Feed the reply chunk by chunk, as a model's stream would arrive.
            let stream = view.downgrade();
            cx.spawn(async move |cx| {
                for chunk in REPLY {
                    cx.background_executor().timer(Duration::from_millis(400)).await;
                    stream.update(cx, |view, cx| view.push_chunk(chunk, cx)).ok();
                }
                // The reply ended: queries run now.
                stream.update(cx, |view, cx| view.finish(cx)).ok();
            })
            .detach();

            cx.new(|cx| Root::new(view, window, cx))
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
