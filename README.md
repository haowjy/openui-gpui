# openui-gpui

Render streaming [OpenUI Lang](https://github.com/thesysdev/openui) natively in
[GPUI](https://www.gpui.rs) with [gpui-component](https://crates.io/crates/gpui-component).
A model replies in OpenUI Lang; `OpenUiView` draws the page live as the reply arrives, using
OpenUI's standard component library.

## Run the demo

Linux needs the native libraries GPUI links against:

```sh
sudo apt install libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev libfontconfig-dev libwayland-dev
```

```sh
cargo run --example demo                  # replays recorded replies, no API key
cargo run -p snapshot                     # renders fixtures mid-stream to snapshots/out/*.png
cargo test                                # streams every fixture one character at a time
```

## Use it

```rust
let view = cx.new(|cx| OpenUiView::new(cx).with_tools(my_tools));
cx.subscribe(&view, |_, _, event: &openui_gpui::ActionEvent, _| { /* continue_conversation, open_url */ }).detach();
// as the model streams (prompted with openui_gpui::SYSTEM_PROMPT):
view.update(cx, |view, cx| view.push_chunk(chunk, cx));
view.update(cx, |view, cx| view.finish(cx));
```

Register `openui_gpui::Assets` with your application for icons.

## Licence

MIT. `assets/` holds OpenUI's standard library spec and system prompt, generated from
`@openuidev/react-ui` 0.20.3 (MIT, Copyright Thesys Inc.; see `assets/LICENSE-openui`).
