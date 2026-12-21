#!/usr/bin/env bash
# Build a self-contained Pages artifact. WABT/wasm-opt, npm and a bundler are not required.
set -euo pipefail
cd "$(dirname "$0")/../.."
metadata=$(cargo metadata --locked --format-version 1 --filter-platform wasm32-unknown-unknown)
readarray -t paths < <(python3 -c '
import json, pathlib, sys
m = json.load(sys.stdin)
assets, = (pathlib.Path(p["manifest_path"]).parent for p in m["packages"] if p["name"] == "gpui-kit-assets")
print(m["target_directory"])
print(assets)
' <<<"$metadata")
target=${paths[0]}
assets=${paths[1]}
out=${1:-"$target/web-demo"}
mkdir -p "$out/assets/fonts"
cargo build --locked --release --target wasm32-unknown-unknown -p openui-web-demo
wasm-bindgen --target web --no-typescript --remove-name-section --out-dir "$out" \
  "$target/wasm32-unknown-unknown/release/openui_web_demo.wasm"
cp examples/web/index.html "$out/"
size=$(wc -c < "$out/openui_web_demo_bg.wasm")
sed "s/WASM_SIZE/$size/" examples/web/replay.js > "$out/replay.js"
python3 - "$assets/assets/icons" "$out/assets/icons.json" <<'PYCODE'
import json, pathlib, sys
with open(sys.argv[2], "w") as out:
    json.dump({f"icons/{p.name}": p.read_text() for p in sorted(pathlib.Path(sys.argv[1]).glob("*.svg"))},
              out, separators=(",", ":"))
PYCODE
cp "$assets/LICENSE-LUCIDE" "$out/assets/"
cp examples/web/fonts/* "$out/assets/fonts/"
echo "$out"
