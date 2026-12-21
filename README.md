# openui-gpui

Render [OpenUI Lang](https://github.com/thesysdev/openui) natively in
[GPUI](https://www.gpui.rs), live, as the model writes it. No webview, no JavaScript.

**[Live web demo](https://haowjy.github.io/openui-gpui/)**: recorded OpenUI Lang replies streamed
into this same renderer, compiled to WebAssembly and drawn with WebGL2.

[![The web demo mid-reply: a Q3 sales review building in the browser, with a weekly revenue line chart and stacked monthly orders drawn and a third chart still loading, beside the OpenUI Lang source streaming in with characters, chars/s and frame time](https://raw.githubusercontent.com/haowjy/openui-gpui/main/docs/web-demo.png)](https://haowjy.github.io/openui-gpui/)

![A model's OpenUI Lang reply streaming in on the left while the native GPUI page builds on the right: KPI cards, tabs, a table and a stacked bar chart, with the parse time and element count rising in the status bar](https://raw.githubusercontent.com/haowjy/openui-gpui/main/docs/demo.gif)

OpenUI Lang is the compact language a model writes to describe a user interface instead of
answering in prose: one statement per line, components called by name, references that can
arrive before or after what they point to.

```text
root = Stack([title, stats, ask])
title = CardHeader("Orders", "Today so far")
stats = Card([TextContent("Open orders", "small"), TextContent("" + orders.open, "large-heavy")])
ask = Button("Explain the trend", Action([@ToAssistant("Explain today's orders")]))
orders = Query("count_orders", {}, {open: 0})
```

The model learns the components from a system prompt. `OpenUiView` re-parses the reply after
every chunk and draws the page so far with [gpui-component](https://crates.io/crates/gpui-component)
widgets.

One crate holds both halves that OpenUI's React packages split in two: the streaming renderer
(what `@openuidev/react-lang` does) and OpenUI's standard component library (what
`@openuidev/react-ui` provides). `Registry` swaps any component for your own, or starts empty
for a library of your own ([Your own components](#your-own-components)).

- **All 82 components** of OpenUI's standard library render. That library is the one OpenUI
  ships with its React renderer (`openuiLibrary` in `@openuidev/react-ui` 0.20.3); this crate
  bundles its spec and system prompt in `assets/`, and each component is drawn to match the
  React version's props, variants and behaviour: layout, content, tables, nine chart kinds
  (bar, line, area, radar, horizontal bar, pie/donut, radial, stacked bar, scatter), forms
  with validation, card blocks, modal. [Table below](#spec-coverage).
- **Streaming**: half-written strings show as they grow, prose fades in word by word,
  statements that haven't arrived hold a placeholder of the right size, and widgets keep
  their state, focus and typed values across every re-parse. A reply cut short keeps what
  arrived and runs no queries. A test streams every fixture through the renderer prefix by
  prefix and fails on any panic.
- **The full language**, through `openui-gpui-lang/`, our fork of
  [wenod/openui-lang](https://github.com/wenod/openui-lang) (passes OpenUI's 1.0 conformance
  fixtures). It streams faster than OpenUI's own JS parser (`@openuidev/lang-core` 1.3.0):
  39 ms against 57 ms for the largest fixture on a Ryzen 9 5900X. It covers `$state`
  bindings, `Query`/`Mutation` with your data tools, actions (`@Set`, `@Run`,
  `@ToAssistant`, `@OpenUrl`), form rules, and edit replies that change only some statements.

## Requirements

A recent stable Rust (tested with 1.100). On Linux, anything built with GPUI links against
these system libraries, so install them once to run the demo or to build your own app on
this crate:

```sh
sudo apt install libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev libfontconfig-dev libwayland-dev
```

macOS needs nothing extra. Windows is untested.

## Try the demo

```sh
git clone https://github.com/haowjy/openui-gpui && cd openui-gpui
cargo run --example demo
```

The demo replays recorded model replies (`fixtures/*.oui`) at reading speed, with no API
key. Pick a reply on the left; change the speed, replay, or open the inspector at the bottom
to see the actions your clicks raise and any parse problems.

### Chat with a model

`examples/chat` streams a real model's reply into the page as you watch. Buttons on the page
that talk to the assistant send the next turn, with the form's values.

```sh
THESYS_API_KEY=sk-th-… cargo run --example chat            # OpenUI Gateway (free google/gemini-3.6-flash-free)
OPENAI_API_KEY=sk-… cargo run --example chat               # OpenAI (gpt-5-mini)
OPENAI_BASE_URL=http://localhost:11434/v1 OPENUI_MODEL=qwen3 cargo run --example chat   # local, no key
```

`OPENUI_MODEL` picks the model. The Gateway gets `openui_gpui::GATEWAY_SYSTEM_PROMPT`: it
builds the prompt itself and corrects the reply against the library while it streams. Other
endpoints get the full `SYSTEM_PROMPT`. `OPENUI_PROMPT=full` sends the full prompt to the
Gateway too.

The chat installs sample data tools from `fixtures/*.tools.json` and describes them in the system
prompt, so a model can write live `Query` dashboards for coding-agent runs and token use
(`list_runs`, `token_usage`), service health (`get_service_stats`), support tickets
(`list_tickets`), and site traffic (`get_daily_traffic`, `get_traffic_sources`, `get_top_pages`).

## Use it in your app

```sh
cargo add openui-gpui gpui-component@0.13
cargo add gpui-pre@=0.3.16 --rename gpui
cargo add gpui-pre-platform@=0.3.16 --rename gpui_platform
```

The GPUI crates are pinned exactly because your app must build against the same GPUI that
gpui-component 0.13 and openui-gpui use; a second copy would give you two incompatible sets of
GPUI types.

[`examples/minimal.rs`](examples/minimal.rs) is a whole app in 60 lines
(`cargo run --example minimal`). The parts that matter:

```rust
// Startup: gpui-component's theme, and the icon set.
gpui_platform::application().with_assets(openui_gpui::Assets).run(|cx: &mut App| {
    gpui_component::init(cx);
    // ... open a window whose root is gpui_component::Root wrapping your view
});

// Prompt the model with openui_gpui::SYSTEM_PROMPT. Then:
let view = cx.new(|cx| OpenUiView::new(cx).with_tools(MyTools));
cx.subscribe(&view, |_, event: &ActionEvent, _| {
    // event.kind: "continue_conversation", "open_url", or a library action's name;
    // event.message, event.params, event.form_state carry the rest. What was typed into a
    // password Input is left out of continue_conversation and open_url events.
})
.detach();
view.update(cx, |view, cx| view.push_chunk(chunk, cx)); // as each chunk arrives
view.update(cx, |view, cx| view.finish(cx));            // when the reply ends; queries run now
view.update(cx, |view, cx| view.stop(cx));              // or when it is cut short; no queries run
```

A `Query("count_orders", {}, …)` statement calls your `Tools` with the tool name and its
arguments:

```rust
use gpui::{App, Task};
use openui_gpui::{ToolError, Tools, Value};

struct MyTools;

impl Tools for MyTools {
    fn call(&self, tool: &str, _args: &Value, _cx: &mut App) -> Task<Result<Value, ToolError>> {
        Task::ready(match tool {
            "count_orders" => Ok(Value::from_json(&serde_json::json!({ "open": 42 }))),
            _ => Err(ToolError::NotFound { tools: vec!["count_orders".into()] }),
        })
    }
}
```

Return a spawned task instead of `Task::ready` for real I/O. If pages load remote images,
install an HTTP client with `cx.set_http_client`: GPUI's default refuses every request.

The parser and runtime are re-exported as `openui_gpui::lang` (the `openui-gpui-lang` crate), for
types such as `lang::runtime::Runtime`, `lang::Plan` or `lang::message`; don't add
`openui-gpui-lang` as a dependency of your own.

### Keep a page with its conversation

A page holds what the person did to it: tabs picked, fields filled, the query results it showed.
`on_state_change` hands you that as a `KeptState` whenever it changes, and `restore` brings it
back on a later view, so a reopened conversation shows the page as it was left:

```rust
let view = cx.new(|cx| {
    OpenUiView::new(cx)
        .on_state_change(|kept, _cx| store(kept.to_context()))  // a serde_json::Value
        .on_error(|problems, _cx| log(problems))                 // parse and tool problems
});

// Later, on a new view:
view.update(cx, |view, cx| {
    if let Some(kept) = KeptState::from_context(&stored) {
        view.restore(kept, cx);
    }
    view.set_source(&reply_text, Reply::Ended, cx);
});
```

What was typed into a password `Input` is never part of it. Saved query results show until
live ones arrive; `view.retry(cx)` fetches failed queries again and `view.refresh(cx)` all of
them.

### Your own components

A library of your own is a LibrarySpec JSON. OpenUI's JavaScript tooling writes it from a
component library (`npx @openuidev/cli generate lib.tsx --spec`); `scripts/library-spec/`
shows how this crate generates the standard one. Load it, then register a render function
for each component:

```rust
let my_library = Arc::new(openui_gpui::Library::from_text(include_str!("my-library.json"))?);
let mut registry = openui_gpui::Registry::standard(); // or Registry::empty()
registry.register("Weather", |el, rcx| {
    let props = openui_gpui::Props::of(el);
    let city = props.text("city").unwrap_or_default();
    div().child(format!("Weather in {city}")).into_any_element()
});
let view = cx.new(|cx| OpenUiView::with_library(my_library, registry, cx));
```

`src/.context/rendering.md` explains how a render function reads props safely mid-stream,
renders children, keeps widget state and runs actions.

## Spec coverage

Every component in OpenUI's standard library (`assets/openui-library.json`), and whether
`Registry::standard()` renders it. "Renders" means drawn natively with the component's
props, variants and interactions as in OpenUI's React renderer, not a placeholder.

<!-- coverage: generated by `cargo run --example coverage -- --write` -->
82 of 82 components render.

| Group | Components | Rendered |
|---|---|---|
| Layout | `Stack`, `Tabs`, `TabItem`, `Accordion`, `AccordionItem`, `Steps`, `StepsItem`, `Carousel`, `Separator`, `Modal` | 10/10 |
| Content | `Card`, `CardHeader`, `TextContent`, `MarkDownRenderer`, `Callout`, `TextCallout`, `Image`, `ImageBlock`, `ImageGallery`, `CodeBlock`, `InlineHeader` | 11/11 |
| Tables | `Table`, `Col`, `EditableTable` | 3/3 |
| Charts (2D) | `BarChart`, `LineChart`, `AreaChart`, `RadarChart`, `HorizontalBarChart`, `Series` | 6/6 |
| Charts (1D) | `PieChart`, `RadialChart`, `SingleStackedBarChart`, `Slice` | 4/4 |
| Charts (Scatter) | `ScatterChart`, `ScatterSeries`, `Point` | 3/3 |
| Forms | `Form`, `FormControl`, `Label`, `Input`, `TextArea`, `Select`, `SelectItem`, `DatePicker`, `Slider`, `CheckBoxGroup`, `CheckBoxItem`, `RadioGroup`, `RadioItem`, `SwitchGroup`, `SwitchItem`, `Chips`, `ChipItem`, `OptionCards`, `OptionCard` | 19/19 |
| Buttons | `Button`, `Buttons`, `IconButton` | 3/3 |
| Data Display | `TagBlock`, `Tag`, `Icon`, `EntityList`, `ListBlock`, `ListItem` | 6/6 |
| Cards | `SnippetCardBlock`, `SnippetCardItem`, `OverviewCardBlock`, `OverviewCardItem`, `ContextCardBlock`, `ContextCardItem`, `CompositeCardBlock`, `CompositeCardItem`, `VisualCardBlock`, `VisualCardItem`, `Text`, `BoldText`, `IconText`, `ImageText`, `ImageTextLarge`, `MetricIndicatorInline`, `MetricIndicatorWithStrikethrough` | 17/17 |
<!-- /coverage -->

## Develop

Working on the crate itself, from a clone:

```sh
cargo test                                  # streams every fixture through the renderer (~20 s)
cargo test --release --test stream_prefixes -- --ignored   # the same, one character at a time
cargo run -p openui-gpui-lang --release --example bench  # parse + evaluate cost per streamed fixture
cargo run -p snapshot -- agent-control      # renders a fixture mid-stream to snapshots/out/*.png
cargo run --example coverage                # prints the Spec coverage table above
```

## Licence

MIT. `assets/` holds OpenUI's standard library spec and system prompt, generated from
`@openuidev/react-ui` 0.20.3 (MIT, Copyright Thesys Inc.; see `assets/LICENSE-openui`).
