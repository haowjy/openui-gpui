# Changelog

All notable changes to `openui-gpui` and `openui-gpui-lang` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and both crates share one version in lockstep under [Semantic Versioning](https://semver.org/).

## [0.3.0] - 2026-12-21

### Added
- `OpenUiView` keeps a page with its conversation: `kept()` returns a `KeptState` (changed state and saved query reads), `restore(kept, cx)` brings it back, `on_state_change` reports changes. Password input never reaches it, even through a query's arguments or results. (#23)
- `OpenUiView::on_error`, `retry` (failed queries only), `refresh` (every query) and `is_query_loading`. Framed replies (`]]>openui:content`, `]]>openui:context`, `]]>openui:end`) are read while they stream, and their context restores the page. (#23)
- `Library::builder()` and `extend()` add or remove components, functions and actions; a function's closure lives on its definition (`CallBuilder::run`). `Library::prompt` and `gateway_config` write the system prompt and Gateway config, byte-identical to React's for the standard library. (#23)
- `openui_gpui::lang` re-exports `openui-gpui-lang`, and `KeptState`, `SavedRead`, `Problem`, `ComponentGroup`, `merge` and `merge_with_root` are exported at the top level, so a host needs no direct dependency on the language crate. (#23)
- Syntax highlighting and a copy button on `CodeBlock` and Markdown code fences. Streamed code is highlighted incrementally, one line at a time, so a 24 KiB block stays inside a 60 Hz frame per draw. (#23)
- `openui_gpui::theme::apply_openui_theme(mode, cx)`, an opt-in light and dark preset with OpenUI React's canvas, card surfaces, radii and blue accent. `cargo run -p snapshot -- --openui-theme` renders with it. (#23)
- Every chart shows a tooltip on hover, and clicking a legend entry hides or shows its series or slice and rescales the chart; the last visible entry can't be hidden. (#23)
- `Slider` follows `variant`: `continuous` has editable number boxes, `discrete` a stepped dropdown and tick dots. `Input` follows `type: "number" | "email" | "url"`. (#23)
- `EditableTable` date cells open a calendar and read `Jan 15, 2024`; url cells validate and link; arrows and Tab move between cells, Enter or F2 edits a text, number or url cell, and Enter, F2 or Space opens a select cell's menu; edits stay staged until Save Changes. (#23)
- Clicking a `FormControl`'s label focuses its `Input` or `TextArea`, as OpenUI's React renderer does. (#23)
- Action props written as legacy v0.1 objects (`{ type, params, url, context }`) run like action plans. (#23)

### Changed
- Charts are drawn like OpenUI React's: monotone curves, gradient area fills, rounded tops on stacked bars, rounded radial ends, `%` in radial and stacked-bar legends, scatter axes fitted to the data. Donut legends sit below the chart and the centre total is gone. (#23)
- A chart holds its loading skeleton until its first value streams in, instead of drawing an empty grid or ring. A finished chart with no values says "No data to chart". (#23)
- `Accordion` has no outer border, `Callout` is a strip with a coloured left edge, and `Card` has a light shadow, as in OpenUI React. (#23)
- A `Form` validates only the controls it draws, so a required field in a closed tab no longer blocks Submit. Untouched defaults (`defaultValue`, `defaultChecked`) count in the submitted form state. (#23)
- Breaking: `OpenUiView::with_library(library, registry, cx)` takes the context and warms the code grammars, as `new` does. (#23)
- Breaking: `Value::Bind` holds an `Arc<Binding>` (the target and an optional `$x = expr($value)` transform). Build one with `Value::bind(target, transform)`; a component reads it with `Props::binding(name)` and writes through it with `RuntimeHandle::write_binding(&binding, value, cx)`, which replaces `RuntimeHandle::write`. (#23)
- Breaking: `SavedRead::value` is an `Arc<Value>`, so saving a page doesn't copy query results. `Runtime::restore` takes a `KeptState` and returns the effects to run. (#23)

### Fixed
- `$x = expr($value)` bindings apply their transform in every bound control, including `Callout`'s `visible` and `Modal`'s `open`; before, the transform was dropped. (#23)
- Queries asking the same tool with the same arguments share one fetch, and a query reading one in flight shows as loading. Mutation errors appear in `problems()`, and two mutations running at once each keep their follow-up steps. (#23)
- `pattern` rules accept JavaScript lookaround and backreferences and are compiled once, not on every draw. A `min`, `max`, `minLength` or `maxLength` rule whose bound isn't a number no longer fails every value. (#23)
- `Icon` finds Lucide icons written in any casing or word order (`check-circle`, `CheckCircle`) and by their old names (`home`, `edit`, `trash-2`, `alert-triangle`). (#23)
- `DatePicker` ranges store `null` until both ends are picked, so `required` catches half a range, and they read `{ from, to }` values as well as `[from, to]`. (#23)
- Card blocks send OpenUI React's click context keys (`itemSubtitle`, `itemMetricValue`, `itemBody`, …), pass image `alt` text, balance 3-column grids, and render inline Markdown in their text, as do `InlineHeader` and `OptionCard`. (#23)
- `Table` cells holding a list of components draw the components instead of their text, and wide tables scroll sideways. (#23)
- An `EditableTable` select cell opens from a click anywhere in the cell (before: only on its label) and with Enter, F2 or Space; a value the column doesn't offer shows instead of "Select an option". (#23)

## [0.2.0] - 2026-12-09

### Changed
- `openui-gpui-lang` now shares `Element` nodes via `Arc<Element>` (`Value::Element`, `Parsed::root`, `Eval::{element,root}`, `Runtime::{tree,tree_and_problems}`), cutting streaming evaluation time by 46–76% across fixtures. (#20)

### Fixed
- Schema enum and required-key problems in already-finished statements now report as soon as the statement completes during streaming instead of waiting for the end of the reply. (#18)

## [0.1.1] - 2026-12-09

### Changed
- The README's "Use it in your app" installs `openui-gpui = "0.1"` from crates.io, in place of the git dependency. (#14)
- The README's "Run it" section is split into Requirements (Rust, and the Linux libraries any GPUI build links against), Try the demo, and a Develop section at the end for the test, bench, snapshot and coverage commands. (#14)

### Fixed
- Bar, line and area charts now size category x-axis labels to each band's share of the plot width instead of a fixed 140 px box, so long labels show in full when there is room and truncate cleanly without overlapping on narrow widths. (#19)
- `examples/chat` now installs the sample data tools from `fixtures/*.tools.json` and describes them in the system prompt, so live `Query` dashboards populate with data instead of failing with `ToolError::NotFound`. (#19)
- `examples/chat` now offers Retry on stopped and length-cut turns as well as failed ones, keeps retried earlier turns in place in the conversation, and styles the Stopped state as a visible warning notice matching the length-limit notice. (#19)

## [0.1.0] - 2026-12-09

### Added
- Native GPUI streaming renderer (`OpenUiView`) covering all 82 components of OpenUI's standard library (`@openuidev/react-ui` 0.20.3) with `gpui-component` widgets, mid-stream placeholders, preserved widget state across re-parses, and custom component registration via `Registry`.
- `openui-gpui-lang`: Rust parser, streaming parser, evaluator, runtime, edit merge, and message format for OpenUI Lang 1.0 (`$state`, `Query`/`Mutation` tools, `@Set`/`@Run`/`@ToAssistant`/`@OpenUrl` actions, form validation, `stop` vs `finish`).
- `demo`, `chat` (OpenAI-compatible SSE and OpenUI Gateway), and `minimal` examples, plus headless snapshot and prefix-streaming test harnesses.
