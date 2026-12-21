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
- **Scrolling is the browser's.** `#scroller` is a native scroll area whose `#track` is as tall
  as the transcript GPUI laid out (GPUI reports it through `launch`'s `layout` callback). The
  canvas is `position: sticky` at the scroll area's size and draws the transcript at the scroll
  position (`scroll_to`), so wheel and trackpad momentum, the scrollbar, keyboard paging and touch
  panning are the browser's own. The canvas stays viewport-sized, clear of canvas size limits.
  - Wheel events are stopped before GPUI's canvas listener (which would cancel them), except
    sideways ones, which scroll wide tables inside the canvas, and any over something GPUI drew
    above the transcript, such as a dialog or an open dropdown (`wheel_scrolls_page`).
  - GPUI takes keys in a hidden textarea, where the browser would move a caret, so `replay.js`
    pages the scroll area for PageUp/PageDown/Home/End/arrows that GPUI leaves unhandled, and for
    Space while nothing in the canvas has focus (`canvas_focused`).
  - Rejected: one canvas per turn sized to its content. A tall answer would still hit canvas
    size limits, and every turn would be a separate GPUI window with its own frame loop.
- **Canvas size.** GPUI appends its canvas to `<body>` and watches it with a `ResizeObserver`;
  `replay.js` moves it into `#track`. Chrome's device emulation (DevTools device mode, automated
  screenshots with a device scale factor) reports the canvas's device-pixel size in CSS pixels,
  which would make GPUI draw everything that many times too large; `replay.js` replaces a size
  that disagrees with `devicePixelRatio`. Real screens and browser zoom are unaffected.
- **Crisp text, little glue.** The source panel and stats are plain DOM text, appended as chunks
  arrive. The page drives the transcript with `ask`, `push`, `finish`, `stop`, `restart` and
  `set_dark`, plus the scrolling calls above.
- **One theme.** The CSS custom properties in `index.html` copy `openui_gpui::theme`'s light and
  dark palettes; the theme button switches both.
- **One typeface.** Inter (the family OpenUI's React components set) and JetBrains Mono, from
  `fonts/`, are declared with `@font-face` for the chrome and fetched by `replay.js` for the
  canvas, so the browser downloads each file once. They are static weights (400, 500, 600, 700
  and italic; mono 400), because GPUI's text system can't pick a weight from a variable font,
  subset to Latin, punctuation, arrows and math symbols; glyphs outside the subset fall back to
  the browser's fonts. Both are OFL (licences beside them). To rebuild a file from the upstream
  release (Inter 4.1 `extras/ttf`, JetBrains Mono 2.304 `fonts/ttf`):

  ```sh
  pyftsubset Inter-Regular.ttf --no-hinting --desubroutinize \
    --layout-features='kern,liga,calt,tnum,case,ccmp,locl,mark,mkmk' \
    --unicodes='U+0000-017F,U+0192,U+02C6-02DC,U+2000-206F,U+2070-209F,U+20A0-20CF,U+2100-215F,U+2190-21FF,U+2200-22FF,U+2318,U+2325,U+2387,U+238B,U+23CE,U+25A0-25FF,U+2713-2717' \
    --output-file=examples/web/fonts/Inter-Regular.ttf
  ```

Each new question appends a turn below the previous ones instead of replacing the conversation:
it reads as a chat, earlier answers stay interactive, and the user bubble shows which question
each answer belongs to. The source panel and stats follow the latest answer. The transcript
follows the end of the streaming answer until the reader scrolls up; reaching the bottom again,
End, or the "Jump to latest" button that appears meanwhile resumes it.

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
of the transcript is untested on real devices), decide on a compressed download budget, and review
image reliability and accessibility.
