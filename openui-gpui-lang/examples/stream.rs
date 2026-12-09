//! A model's reply arriving in chunks: each chunk parses to a page the host can draw, the query
//! runs once the stream ends, and its answer updates the page.
//!
//! `cargo run --example stream`

use std::sync::Arc;

use openui_gpui_lang::runtime::{Effect, Reply, Runtime};
use openui_gpui_lang::{Element, Library, Stream, Value};

fn main() {
    // The components a model may use. Here, the conformance suite's test library.
    let lib = Arc::new(Library::from_text(include_str!("../tests/fixtures/openui-1.0/library.json")).unwrap());

    let reply = [
        "root = Stack([title, Metric(\"Open tickets\", @Count(tickets.rows))",
        "])\ntitle = Text(\"Support\", \"heading\")\n",
        "tickets = Query(\"list_tickets\", {}, {rows: []})",
    ];

    let mut stream = Stream::new();
    let mut page = Runtime::new(lib.clone());
    for (i, chunk) in reply.iter().enumerate() {
        page.set_program(stream.push(chunk, false, &lib), Reply::Streaming);
        println!("after chunk {}: {}", i + 1, show(&page));
    }

    // Queries run once the stream ends; the host fetches and hands the answer back.
    for effect in page.set_program(stream.push("", true, &lib), Reply::Ended) {
        if let Effect::Fetch { id, tool, .. } = effect {
            println!("fetch {tool}");
            let rows = Value::from_json(&serde_json::json!({ "rows": [{ "id": 1 }, { "id": 2 }, { "id": 3 }] }));
            page.deliver(id, Ok(rows), 0);
        }
    }
    println!("with data: {}", show(&page));
}

/// The page as one line: each component with its props.
fn show(page: &Runtime) -> String {
    let (tree, _problems) = page.tree();
    tree.map(|e| element(&e)).unwrap_or_else(|| "(nothing yet)".into())
}

fn element(e: &Element) -> String {
    let props: Vec<String> = e
        .props
        .iter()
        .map(|(k, v)| match v {
            Value::List(items) => {
                let items: Vec<String> = items
                    .iter()
                    .map(|i| match i {
                        Value::Element(c) => element(c),
                        Value::Pending => "(pending)".into(),
                        other => other.to_json().to_string(),
                    })
                    .collect();
                format!("{k}: [{}]", items.join(", "))
            }
            Value::Element(c) => format!("{k}: {}", element(c)),
            other => format!("{k}: {}", other.to_json()),
        })
        .collect();
    format!("{}({})", e.name, props.join(", "))
}
