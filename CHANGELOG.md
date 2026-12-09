# Changelog

All notable changes to `openui-gpui` and `openui-gpui-lang` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and both crates share one version in lockstep under [Semantic Versioning](https://semver.org/).

## [0.1.0] - 2026-12-09

### Added
- Native GPUI streaming renderer (`OpenUiView`) covering all 82 components of OpenUI's standard library (`@openuidev/react-ui` 0.20.3) with `gpui-component` widgets, mid-stream placeholders, preserved widget state across re-parses, and custom component registration via `Registry`.
- `openui-gpui-lang`: Rust parser, streaming parser, evaluator, runtime, edit merge, and message format for OpenUI Lang 1.0 (`$state`, `Query`/`Mutation` tools, `@Set`/`@Run`/`@ToAssistant`/`@OpenUrl` actions, form validation, `stop` vs `finish`).
- `demo`, `chat` (OpenAI-compatible SSE and OpenUI Gateway), and `minimal` examples, plus headless snapshot and prefix-streaming test harnesses.
