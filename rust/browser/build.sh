#!/bin/sh
# Run from any directory. Only the generated bindings execute JavaScript.
set -eu
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="$PWD/target"
if [ -n "${VALETUDO_BROWSER_CARGO_HOME:-}" ]; then
    export CARGO_HOME="$VALETUDO_BROWSER_CARGO_HOME"
fi
if [ "$(wasm-bindgen --version)" != "wasm-bindgen 0.2.130" ]; then
    echo "Expected wasm-bindgen-cli 0.2.130 on PATH" >&2
    exit 1
fi
cargo build --locked --lib --release --target wasm32-unknown-unknown
# Populate a clean tree so stale chunks from earlier builds never ship.
stage=$(mktemp -d "$CARGO_TARGET_DIR/bundle.XXXXXX")
trap 'rm -rf "$stage"' EXIT
out="$stage/assets"
mkdir -p "$out/files"
wasm-bindgen --target web --no-typescript --out-name valetudo --out-dir "$out" \
    target/wasm32-unknown-unknown/release/valetudo_browser.wasm
# Run the generated web loader in both the page and the map worker.
printf '\nawait __wbg_init();\n' >> "$out/valetudo.js"
cp web/* "$out/"
# Serve the original local artwork and music on demand. Decode at build
# time so the renderer also works without browser DecompressionStream.
for asset in robot.json keygen.xm; do
    gzip -dc "../../frontend/src/assets/raw/$asset.gz" > "$out/files/$asset"
done
cp THIRD_PARTY.md ../../LICENSE "$out/"
public=../../frontend/public
cp "$public"/*.png "$public"/favicon.ico "$public"/manifest.json "$public"/robots.txt "$out/"
cp ../../frontend/src/assets/icons/*.svg "$out/"
cp fonts/fonts.css "$out/"
cp fonts/files/* "$out/files/"
dest="$CARGO_TARGET_DIR/assets"
if [ -e "$dest" ]; then
    mv "$dest" "$stage/previous"
fi
if ! mv "$out" "$dest"; then
    if [ -d "$stage/previous" ]; then mv "$stage/previous" "$dest"; fi
    exit 1
fi
printf 'VALETUDO_ASSETS=%s\n' "$dest"
