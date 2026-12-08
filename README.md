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
cargo test                                # streams every fixture, drawing every 16th prefix and each line break
cargo test --release -- --ignored         # every prefix, one character at a time (~30 s)
```

## Chat with a model

`examples/chat` streams a real model's reply into the page as you watch. Buttons on the page
that talk to the assistant send the next turn with the form's values.

```sh
THESYS_API_KEY=sk-th-… cargo run --example chat            # OpenUI Gateway (free google/gemini-3.6-flash-free)
OPENAI_API_KEY=sk-… cargo run --example chat               # OpenAI (gpt-5-mini)
OPENAI_BASE_URL=http://localhost:11434/v1 OPENUI_MODEL=qwen3 cargo run --example chat
```

`OPENUI_MODEL` picks the model. The Gateway gets `openui_gpui::GATEWAY_SYSTEM_PROMPT` (it
builds the prompt and corrects the reply against the library); other endpoints get the full
`SYSTEM_PROMPT`. Set `OPENUI_PROMPT=full` to send the full prompt to the Gateway too.

## Use it

```rust
let view = cx.new(|cx| OpenUiView::new(cx).with_tools(my_tools));
cx.subscribe(&view, |_, _, event: &openui_gpui::ActionEvent, _| { /* continue_conversation, open_url */ }).detach();
// as the model streams (prompted with openui_gpui::SYSTEM_PROMPT, or GATEWAY_SYSTEM_PROMPT):
view.update(cx, |view, cx| view.push_chunk(chunk, cx));
view.update(cx, |view, cx| view.finish(cx));
```

Call `gpui_component::init(cx)` at startup and wrap your window in `gpui_component::Root`.
Register `openui_gpui::Assets` with your application for icons, and install an HTTP client
(`cx.set_http_client`) if pages load remote images — GPUI's default refuses every request.

## Licence

MIT. `assets/` holds OpenUI's standard library spec and system prompt, generated from
`@openuidev/react-ui` 0.20.3 (MIT, Copyright Thesys Inc.; see `assets/LICENSE-openui`).
