# openui-gpui

A Rust crate that renders streaming OpenUI Lang in GPUI with gpui-component.

- Parsing and the runtime come from `openui-gpui-lang/`, our fork of wenod/openui-lang 0.1.1
  with its history. Change it there. It is a workspace crate published to crates.io under its
  own name (crates.io's `openui-lang` is upstream's, without these changes). Releasing both
  crates is automated via PR labels (`release:patch|minor|major`); see `docs/releasing.md`.
  After changing how it parses, lowers or evaluates, compare
  `cargo run -p openui-gpui-lang --release --example bench` (per-stream cost of four fixtures in
  8-character chunks) before and after.
- GPUI is `gpui-pre` =0.3.16 (renamed `gpui`), the version gpui-component 0.13 builds on.
- How rendering works, element keys and widget state, and how to add a component group:
  `src/.context/rendering.md`.
- `fixtures/*.oui` are recorded replies; every one is streamed by `tests/stream_prefixes.rs`,
  listed in the demo, and rendered by `cargo run -p snapshot`. `cargo test` draws every 16th
  prefix plus both sides of each line break (~20 s in debug); the one-character sweep is
  ignored by default (~4 min in debug): run `cargo test --release --test stream_prefixes --
  --ignored` after changing how partial input is parsed or drawn. A bare `-- --ignored` also runs
  `tests/drive_form.rs`, which opens a real window: prefix it with `WAYLAND_DISPLAY="" xvfb-run -a`.
- `examples/minimal.rs` is quoted by the README's "Use it in your app"; change both together.
- `examples/chat` is the live mode (OpenAI-compatible SSE via `ureq` on a worker thread;
  Gateway gets `GATEWAY_SYSTEM_PROMPT`). Without a key, verify it against a local mock SSE
  server; never print or log the key.
- Automated checks run headless: `cargo run -p snapshot`, or a harness on `HeadlessAppContext`.
  A test that clicks aims at laid-out bounds, not guessed coordinates: gpui-component widgets
  register theirs (`gpui_base::test_support::find_all`, as `tests/interaction.rs` does).
  Don't open windows on the developer's desktop (examples, `tests/drive_form.rs`): they take
  focus from what the person is doing. Run those only on an off-screen display such as Xvfb,
  or when the person asks.
- Look at the snapshot PNGs after changing a renderer. Pass `--font "Fira Sans"` where the
  system UI font is variable: the headless text system can't pick bold from a variable font.
- Remote images (`Image`, `ImageBlock`, `ImageGallery`, `ListItem` URLs) load only when the host
  installs an HTTP client (`cx.set_http_client`): GPUI's default refuses every request. The demo, chat
  example and snapshot harness use `examples/common::UreqClient`.
