#!/bin/sh
# Check a complete local release twice, with locked dependency sets.
set -eu
cd "$(dirname "$0")/../.."
unset VALETUDO_CONFIG_PATH VALETUDO_ASSETS VALETUDO_SERVICE_FIXTURE VALETUDO_EMBED_UI PORT
(
    cd rust/browser
    if [ -n "${VALETUDO_BROWSER_CARGO_HOME:-}" ]; then
        export CARGO_HOME="$VALETUDO_BROWSER_CARGO_HOME"
    fi
    cargo fmt --check
    cargo test --locked
    cargo clippy --locked --all-targets --all-features -- -D warnings
    cargo clippy --locked --target wasm32-unknown-unknown --all-targets --all-features -- -D warnings
)
sh rust/app/package.sh
previous=$(mktemp -d "$PWD/rust/app/target/compare.XXXXXX")
trap 'rm -rf "$previous"' EXIT
cp rust/app/target/dist/valetudo "$previous/"
cp -R rust/browser/target/assets "$previous/"
sh rust/app/package.sh
diff -r "$previous/assets" rust/browser/target/assets
cmp "$previous/valetudo" rust/app/target/dist/valetudo
echo 'Both builds produced byte-identical assets and executables.'
python3 -B rust/checks/package.py
(
    cd rust/browser
    sh tests/bundle.sh
    node tests/dom/simulator.mjs --package
)
