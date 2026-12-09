# openui-lang

> **Vendored copy.** This is [wenod/openui-lang](https://github.com/wenod/openui-lang) 0.1.1
> (MIT), imported with its history into openui-gpui and changed here for the renderer:
> faster streaming, pending slots for unresolved references, and stop versus finish. The
> licences in this directory still apply. Changes meant for upstream go there as PRs.

[OpenUI Lang](https://github.com/thesysdev/openui) in Rust. OpenUI Lang is the compact language a model writes to describe a user interface. This crate reads it, checks it and runs it without any UI, so a native app, a game engine, a terminal or a server can draw or check what a model wrote.

It is a port of OpenUI's own `@openuidev/lang-core`, and it passes the full upstream conformance suite.

This is an unofficial implementation and is not affiliated with Thesys, the authors of OpenUI.

## What it does

- **Parses** a whole program, or one arriving in chunks. Every chunk gives a valid page, and the end result equals a whole parse.
- **Evaluates** a page into plain components with props, bindings and action plans that your renderer draws.
- **Runs** a page: state, forms and their rules, queries, mutations and actions. The runtime never acts by itself. It hands back effects (fetch this, redraw, an action reached the host) and your app carries them out.
- **Merges edits.** A model can send only the statements it changed.
- **Checks** a program and lists every problem with a hint the model can act on. Hosts can refuse mutations or `@Run`, or allow only certain data tools.
- **Treats model output as untrusted**, with limits on nesting, size and evaluation steps.

No UI toolkit, no async runtime, no JavaScript and no C code.

## Conformance

| | |
| --- | --- |
| Language | OpenUI Lang 1.1 ([spec/language.md](https://github.com/thesysdev/openui/blob/main/spec/language.md)) |
| Upstream fixtures | `spec/fixtures/1.0`, copied unchanged into [`tests/fixtures/openui-1.0`](tests/fixtures/openui-1.0) |
| Program cases | 59 of 59 pass: grammar, streaming, evaluation, state, actions, errors, entry, editing, and form validation rules. Streaming cases pass both chunk by chunk and as one parse. |
| Interaction cases | 12 of 12 pass: clicks and typing replayed on the running page |
| Beyond the fixtures | Every fixture program cut at every character still equals a whole parse. The 1.1 additions (fences, maths over lists, expression defaults, queries that wait for each other, `query-cycle`) and lang-core 1.2's named prop types have their own tests in [`tests/spec_1_1.rs`](tests/spec_1_1.rs), since the upstream fixtures are still 1.0. |
| Reference implementation | `@openuidev/lang-core` 1.2.0, without `dataSources` |

Run them with `cargo test`. `cargo run --release --example bench` streams four of the renderer's
recorded replies in 8-character chunks, rebuilding the page after each, and prints the cost per reply.

## Example

```rust
use std::sync::Arc;
use openui_lang::runtime::{Effect, Runtime};
use openui_lang::{Library, Stream, Value};

let lib = Arc::new(Library::from_text(&library_json)?);
let mut stream = Stream::new();
let mut page = Runtime::new(lib.clone());

// As the model's reply arrives:
page.set_program(stream.push(chunk, is_last_chunk, &lib), true);
let (tree, problems) = page.tree(); // draw `tree`

// When the reply ends, queries run. Fetch, then hand the answer back:
for effect in page.stream_ended() {
    if let Effect::Fetch { id, tool, args, .. } = effect {
        let answer: Value = call_your_tool(&tool, &args);
        page.deliver(id, Ok(answer), now_ms);
    }
}
```

The whole thing runs with `cargo run --example stream`:

```text
after chunk 1: Stack(children: [Metric(label: "Open tickets", value: 0)])
after chunk 2: Stack(children: [Text(text: "Support", variant: "heading"), Metric(label: "Open tickets", value: 0)])
after chunk 3: Stack(children: [Text(text: "Support", variant: "heading"), Metric(label: "Open tickets", value: 0)])
fetch list_tickets
with data: Stack(children: [Text(text: "Support", variant: "heading"), Metric(label: "Open tickets", value: 3)])
```

## What your app does

- Draw the components. The crate has no widgets. You map each component name in your library to your own view.
- Carry out effects: call data tools for `Fetch`, schedule `Wake`, and handle `Event`s such as `continue_conversation` or `open_url`.
- Supply the library: a LibrarySpec JSON ([spec/prompt.md](https://github.com/thesysdev/openui/blob/main/spec/prompt.md), section 2), the same file OpenUI's JavaScript tooling uses.

## Not included yet

- Prompt generation from a library (prompt.md). Write the system prompt yourself for now.
- `dataSources` and provenance (lang-core 1.2.0).

## Licence

MIT. The parser, evaluator, runtime, edit merge and message format are a port of OpenUI's `@openuidev/lang-core` (MIT, Copyright Thesys Inc.). Its licence is in [LICENSE-openui](LICENSE-openui), and the vendored fixtures keep theirs in [tests/fixtures/openui-1.0/LICENSE](tests/fixtures/openui-1.0/LICENSE).
