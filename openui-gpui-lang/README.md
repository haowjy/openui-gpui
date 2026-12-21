# openui-gpui-lang

> **A fork of [wenod/openui-lang](https://github.com/wenod/openui-lang) 0.1.1** (MIT), imported
> with its history into [openui-gpui](https://github.com/haowjy/openui-gpui) and published as
> `openui-gpui-lang`. It adds what the renderer needs: faster streaming, pending slots for
> unresolved references, and stop versus finish. The licences in this directory still apply.
> Changes that fit upstream go to wenod/openui-lang as PRs.

[OpenUI Lang](https://github.com/thesysdev/openui) in Rust. OpenUI Lang is the compact language a model writes to describe a user interface. This crate reads it, checks it and runs it without any UI, so a native app, a game engine, a terminal or a server can draw or check what a model wrote.

It is a port of OpenUI's own `@openuidev/lang-core`, and it passes the full upstream conformance suite.

This is an unofficial implementation and is not affiliated with Thesys, the authors of OpenUI.

## What it does

- **Parses** a whole program, or one arriving in chunks. Every chunk gives a valid page, with a pending marker where what it refers to hasn't arrived yet, and the end result equals a whole parse.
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
use openui_gpui_lang::runtime::{Effect, Reply, Runtime};
use openui_gpui_lang::{Library, Stream, Value};

let lib = Arc::new(Library::from_text(&library_json)?);
let mut stream = Stream::new();
let mut page = Runtime::new(lib.clone());

// As the model's reply arrives:
page.set_program(stream.push(chunk, false, &lib), Reply::Streaming);
let (tree, problems) = page.tree(); // Option<Arc<Element>> (static subtrees shared); placeholder for Value::Pending

// When the reply ends, queries run. Fetch, then hand the answer back:
for effect in page.set_program(stream.push("", true, &lib), Reply::Ended) {
    if let Effect::Fetch { id, tool, args, .. } = effect {
        let answer: Value = call_your_tool(&tool, &args);
        page.deliver(id, Ok(answer), now_ms);
    }
}
```

The whole thing runs with `cargo run --example stream`:

```text
after chunk 1: Stack(children: [(pending), Metric(label: "Open tickets", value: 0)])
after chunk 2: Stack(children: [Text(text: "Support", variant: "heading"), Metric(label: "Open tickets", value: 0)])
after chunk 3: Stack(children: [Text(text: "Support", variant: "heading"), Metric(label: "Open tickets", value: 0)])
fetch list_tickets
with data: Stack(children: [Text(text: "Support", variant: "heading"), Metric(label: "Open tickets", value: 3)])
```

## Pending values

While a reply streams, a statement often refers to one written further down
(`root = Stack([title, chart])` before `title = …`). Upstream lang-core (1.3.0 too) drops such
an item from its list, and drops a component whose required prop is such a reference, so the
page shifts as they arrive. This copy leaves a marker in place instead: `Value::Pending`.

- **Where it appears:** only in a component's props, or in a list inside one (data lists and
  objects included), however the component is produced: written directly, or built by an
  expression (`cond ? FormControl(…) : …`, `$show && Card(…)`, an `@Each` template). The
  branch a condition takes fills the slot the condition sits in. Never in state defaults,
  query or function args, action args (`@ToAssistant` context) or computed values
  (`"a" + x`, `@Count(xs)`, a condition's test): an unresolved reference there reads as null,
  as upstream.
- **What is pending:** a reference to a statement not written yet; and a component, written
  inline or as its own statement, that can't be built yet (a required arg the statement being
  streamed hasn't reached; while streaming, an invalid component is held the same way, since
  only the end of the reply settles it). The evaluator checks no args of a component an
  expression builds, so there only a required arg not written yet makes it pending. A
  required prop that is
  pending doesn't drop its component, so a `Form` draws before its `Buttons` line arrives. A
  reference that is part of a cycle is not pending: more text won't resolve it.
- **When:** only while the stream may still grow (`Stream::push(chunk, false, …)`), and in a
  stopped reply, which keeps its last streaming parse ("Ending a reply"). Once it is complete
  (`push(…, true)`, or `parse`), every pending value goes back to what upstream does: the item
  is dropped, the component missing a required prop is dropped. A finished page never holds
  one, so the conformance suite is unchanged.
- **What a host does:** while streaming, draw a placeholder where it sits (one for a run of
  them in a column); in a stopped reply, draw nothing there. Either way, treat a pending prop
  as absent when reading it. It is not null: `is_null()` is false,
  `is_pending()` is true; `to_json` writes it as null; schema checks pass it.

## Ending a reply

`Runtime::set_program(parsed, reply)` says where the reply stands:

- `Reply::Streaming`: more may arrive; queries wait.
- `Reply::Ended`: the reply is complete; queries run.
- `Reply::Stopped`: the reply was cut short (cancelled, connection lost, a length limit). The
  page keeps what arrived, and its queries never run, not even on a refresh or an `@Run`: the
  model didn't finish writing them. Other actions, mutations included, still run when the
  person clicks.

For `Ended`, pass a complete parse: `Stream::push("", true, …)`, or the last chunk with
`complete = true`. No pending value is left, and the result matches `parse` of the whole text.

For `Stopped`, pass the last streaming parse: `Stream::push("", false, …)`. A complete parse
would drop what still waits on text that will never come (a `Form` streamed before its
`Buttons` line, with what the person typed in it, or the whole page when the root waits on a
required prop). The page keeps its pending values, and the host draws each as nothing: no
placeholder, no pulse. A component with a pending required prop stays, the prop absent.

## What your app does

- Draw the components. The crate has no widgets. You map each component name in your library to your own view.
- Carry out effects: call data tools for `Fetch`, schedule `Wake`, and handle `Event`s such as `continue_conversation` or `open_url`.
- Supply the library: a LibrarySpec JSON ([spec/prompt.md](https://github.com/thesysdev/openui/blob/main/spec/prompt.md), section 2), the same file OpenUI's JavaScript tooling uses.
  `Library::builder()` writes one in Rust, and `Library::extend()` adds to or removes from a loaded one; a function added with `.function(name, |f| f.run(...))` is what `@name(...)` calls.
- Prompt the model: `Library::prompt(&PromptOptions)` writes the system prompt for the library as OpenUI's `generateSystemPrompt` does, and `Library::gateway_config` the `]]>openui:config` block for OpenUI Gateway.
- Keep a page: `message::KeptState` holds the state the person changed and the query results read (`Store::changed`, `Runtime::saved`); `Runtime::restore` brings it back, and `message::write` / `message::read` frame it with the program as a stored message.

## Not included yet

- `dataSources` and provenance (lang-core 1.2.0).

## Licence

MIT. The parser, evaluator, runtime, edit merge and message format are a port of OpenUI's `@openuidev/lang-core` (MIT, Copyright Thesys Inc.). Its licence is in [LICENSE-openui](LICENSE-openui), and the vendored fixtures keep theirs in [tests/fixtures/openui-1.0/LICENSE](tests/fixtures/openui-1.0/LICENSE).
