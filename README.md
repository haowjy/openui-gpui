# openui-gpui

Render [OpenUI Lang](https://github.com/thesysdev/openui) natively in
[GPUI](https://www.gpui.rs), live, as the model writes it. A model prompted with OpenUI's
standard component library replies in OpenUI Lang; `OpenUiView` re-parses the reply after
every chunk and draws the page so far with [gpui-component](https://crates.io/crates/gpui-component)
widgets. No webview, no JavaScript.

![An agent-control dashboard streaming in: placeholders at 15%, cards and tabs at 50%, the finished page](docs/streaming.png)

- **All 82 components** of OpenUI's standard library (`openuiLibrary` from
  `@openuidev/react-ui` 0.20.3) render, matched against the React renderer's props and
  variants: layout, content, tables, 13 chart types, forms with validation, card blocks,
  modal. [Table below](#spec-coverage).
- **Streaming**: half-written strings show as they grow, prose fades in word by word,
  statements that haven't arrived hold a placeholder of the right size, and widgets keep
  their state, focus and typed values across every re-parse. A test streams every fixture
  through the renderer prefix by prefix and fails on any panic.
- **The full language**, through [`openui-lang`](https://crates.io/crates/openui-lang)
  (passes OpenUI's 1.0 conformance fixtures): `$state` bindings, `Query`/`Mutation` with
  your data tools, actions (`@Set`, `@Run`, `@ToAssistant`, `@OpenUrl`), form rules, and
  edit replies that change only some statements.

## Run it

You need a recent stable Rust (tested with 1.100). On Linux, GPUI links against these system libraries:

```sh
sudo apt install libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev libfontconfig-dev libwayland-dev
```

macOS needs nothing extra.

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
OPENAI_BASE_URL=http://localhost:11434/v1 OPENUI_MODEL=qwen3 cargo run --example chat
```

`OPENUI_MODEL` picks the model. The Gateway gets `openui_gpui::GATEWAY_SYSTEM_PROMPT`: it
builds the prompt itself and corrects the reply against the library while it streams. Other
endpoints get the full `SYSTEM_PROMPT`. `OPENUI_PROMPT=full` sends the full prompt to the
Gateway too.

### Other commands

```sh
cargo test                                  # streams every fixture through the renderer (~20 s)
cargo test --release -- --ignored           # the same, one character at a time
cargo run -p snapshot -- agent-control      # renders a fixture mid-stream to snapshots/out/*.png
cargo run --example coverage                # prints the coverage table below
```

## Use it in your app

```toml
[dependencies]
openui-gpui = { git = "https://github.com/haowjy/openui-gpui" }
gpui = { package = "gpui-pre", version = "=0.3.16" }   # the GPUI gpui-component 0.13 builds on
gpui-component = "0.13"
```

```rust
use openui_gpui::{ActionEvent, OpenUiView, SYSTEM_PROMPT};

// Prompt the model with SYSTEM_PROMPT (or GATEWAY_SYSTEM_PROMPT for OpenUI Gateway).
let view = cx.new(|cx| OpenUiView::new(cx).with_tools(my_tools));
cx.subscribe(&view, |_, _, event: &ActionEvent, _| {
    // event.kind: "continue_conversation", "open_url", or a library action's name
})
.detach();

// As the reply streams:
view.update(cx, |view, cx| view.push_chunk(chunk, cx));
// When it ends (queries run now):
view.update(cx, |view, cx| view.finish(cx));
```

Call `gpui_component::init(cx)` at startup and wrap your window in `gpui_component::Root`.
Register `openui_gpui::Assets` with your application for icons. If pages load remote images,
install an HTTP client with `cx.set_http_client`: GPUI's default refuses every request.

`Query` and `Mutation` statements reach your data through the `Tools` trait:

```rust
impl openui_gpui::Tools for MyTools {
    fn call(&self, tool: &str, args: &Value, cx: &mut App) -> Task<Result<Value, ToolError>> {
        // fetch, then resolve with the JSON-shaped result
    }
}
```

### Your own components

A library of your own is a LibrarySpec JSON (the file OpenUI's JavaScript tooling writes).
Load it with `Library::from_text`, then register a render function for each component:

```rust
let mut registry = openui_gpui::Registry::standard(); // or Registry::empty()
registry.register("Weather", |el, rcx| {
    let props = openui_gpui::Props::of(el);
    let city = props.text("city").unwrap_or_default();
    div().child(format!("Weather in {city}")).into_any_element()
});
let view = cx.new(|_| OpenUiView::with_library(my_library, registry));
```

`src/.context/rendering.md` explains how a render function reads props safely mid-stream,
renders children, keeps widget state and runs actions.

## Spec coverage

Every component in OpenUI's standard library (`assets/openui-library.json`), and whether
`Registry::standard()` renders it.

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

## Licence

MIT. `assets/` holds OpenUI's standard library spec and system prompt, generated from
`@openuidev/react-ui` 0.20.3 (MIT, Copyright Thesys Inc.; see `assets/LICENSE-openui`).
