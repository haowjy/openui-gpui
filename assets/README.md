# Vendored OpenUI standard library

- `openui-library.json`: `openuiLibrary.toSpec()` — the 82 components of OpenUI's standard
  library, read by `openui_gpui_lang::Library::from_text` (`openui_gpui::standard_library()`).
- `system-prompt.md`: `openuiLibrary.prompt(openuiPromptOptions)` — the system prompt that
  teaches a model this library (`openui_gpui::SYSTEM_PROMPT`).
- `gateway-system-prompt.txt`: `generateSystemPrompt({ cloud: true, library })` — the same
  library as OpenUI Gateway's managed config block; the Gateway assembles the prompt from it
  and checks the reply against the library (`openui_gpui::GATEWAY_SYSTEM_PROMPT`).

Generated from `@openuidev/react-ui` **0.20.3** (with `@openuidev/react-lang` and
`@openuidev/lang-core` 1.3.0) by `scripts/library-spec/gen.mjs`. The packages are MIT, Copyright Thesys Inc.; their licence is
`LICENSE-openui`.

`openui_gpui_lang`'s own generator (`Library::prompt`, `Library::gateway_config`) reproduces both
prompt files byte for byte from `openui-library.json`; tests in `src/lib.rs` pin that. After
regenerating, port any change in `@openuidev/lang-core`'s `parser/prompt.ts` or built-in step
descriptions to `openui-gpui-lang/src/prompt.rs` until they pass.
