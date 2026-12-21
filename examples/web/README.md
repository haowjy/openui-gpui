# OpenUI replay in the browser

This static demo plays recorded `fixtures/*.oui` replies as a chat: pick a question, and its
recorded answer streams into the same `OpenUiView` the desktop examples use, compiled to
WebAssembly. Fixture tools use their bundled mock answers. Nothing is sent to a model, and demo
actions do not submit forms or open external sites. Some fixtures fetch public image URLs
through the browser, subject to normal CORS rules.

## Layout: HTML around one GPUI canvas

The header, the landing page, the OpenUI Lang panel and the composer are HTML; the conversation
is one GPUI canvas between them (`src/lib.rs`, `Transcript`).

- **First paint.** The landing (headline, intro, prompt cards) is static HTML and shows before
  the ~28 MB module arrives. Download progress is a line under the header. A card clicked early
  is marked and starts once the renderer is ready.
- **Scrolling a long transcript.** Every answer is a live `OpenUiView`; their element state,
  scroll and hover all live in GPUI, so the transcript scrolls inside the canvas with one
  `ScrollHandle`. Sizing a canvas to a growing transcript and letting the page scroll would
  need GPUI content heights in JavaScript and run into the browser's canvas size limits.
- **Canvas size.** GPUI appends its canvas to `<body>` and watches it with a `ResizeObserver`;
  `replay.js` moves it into `#stage`, a grid cell, so it follows the layout.
- **Crisp text, little glue.** The source panel and stats are plain DOM text, appended as chunks
  arrive. The JavaScript API is five calls: `ask`, `push`, `finish`, `stop`, `restart`, plus
  `set_dark`.
- **One theme.** The CSS custom properties in `index.html` copy `openui_gpui::theme`'s light and
  dark palettes; the theme button switches both. The chrome uses the system UI font; the canvas
  uses the bundled DejaVu fonts.

Each new question appends a turn below the previous ones instead of replacing the conversation:
it reads as a chat, earlier answers stay interactive, and the user bubble shows which question
each answer belongs to. The source panel and stats follow the latest answer. The transcript
follows the end of the streaming answer until the reader scrolls up; reaching the bottom again
resumes it.

The stats line shows characters received, seconds, characters per second, the 95th-percentile
time GPUI spent in the animation-frame callbacks that drew newly pushed text, and the status.
That frame time is main-thread time, not GPU execution. Replay mode has no live model; the
header leaves room for a Replay/Live switch if one is added.

The prompt cards live in `index.html` (`data-fixture` names a fixture; the text is the question
shown as the user's turn). To show another fixture, add a card.

## Run locally

From the repository root, install the `wasm32-unknown-unknown` Rust target and
the `wasm-bindgen-cli` version listed for `wasm-bindgen` in `Cargo.lock`, then run:

```sh
examples/web/build.sh
python3 -m http.server 8000 --bind 127.0.0.1 --directory target/web-demo
```

Open `http://127.0.0.1:8000/`. If Cargo uses a custom target directory, use
the output directory printed by the build script. Bash and Python 3 are
required; no bundler is needed. The static host must serve `.wasm` as
`application/wasm`. The app is single-threaded and does not require
cross-origin isolation.

WebGL2 is the default. Try `?backend=webgpu` to force WebGPU or `?backend=auto`
for GPUI's automatic backend selection. Forced WebGPU initialized but did not
produce visible frames in the headless Chrome tests; that configuration is
experimental. `?fixture=release-notes` starts that card's question once the renderer is ready.

## GitHub Pages

The manual `web-demo.yml` workflow builds a static artifact and deploys it
only when dispatched on the default branch. Set the repository's Pages
source to **GitHub Actions** before dispatching it. Everything is loaded
relative to the page, including under the project path `/openui-gpui/`; no
custom HTTP headers or domain are required. The repository README links the
demo at `https://haowjy.github.io/openui-gpui/`; that link works only after
this workflow has deployed once from the default branch.

The canvas does not expose the rendered fixture widgets as semantic HTML.
Before public launch, verify a browser and input-device matrix (touch scrolling
of the transcript is untested), decide on a compressed download budget, and review
image reliability and accessibility.
