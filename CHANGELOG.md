# Changelog

All notable changes to `openui-gpui` and `openui-gpui-lang` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and both crates share one version in lockstep under [Semantic Versioning](https://semver.org/).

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
