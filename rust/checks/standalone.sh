#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/rust/app/target/tests}"
for crate in app robot drivers services protocols mqtt browser; do
    if [ "$crate" = browser ] && [ -n "${VALETUDO_BROWSER_CARGO_HOME:-}" ]; then export CARGO_HOME="$VALETUDO_BROWSER_CARGO_HOME"; fi
    cargo test --locked --manifest-path "rust/$crate/Cargo.toml"
done
