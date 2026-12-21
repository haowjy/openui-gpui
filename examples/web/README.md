# OpenUI replay in the browser

This static demo feeds the recorded `fixtures/*.oui` replies into the same
`OpenUiView` used by the desktop example. The browser toolbar controls the
replay; GPUI paints and handles input in the canvas. Fixture tools use their
bundled mock answers. Nothing is sent to a model, and demo actions do not
submit forms or open external sites. Some fixtures fetch public image URLs
through the browser, subject to normal CORS rules.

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
experimental. Use `?fixture=release-notes` to open a different recording.

## GitHub Pages

The manual `web-demo.yml` workflow builds a static artifact and deploys it
only when dispatched on the default branch. Set the repository's Pages
source to **GitHub Actions** before dispatching it. Everything is loaded
relative to the page, including under the project path `/openui-gpui/`; no
custom HTTP headers or domain are required.

The canvas does not expose the rendered fixture widgets as semantic HTML.
Before public launch, verify a browser and input-device matrix, decide on a
compressed download budget, and review image reliability and accessibility.
