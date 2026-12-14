#!/bin/sh
# Differential test harness for separate Rust and upstream checkouts.
set -eu
cd "$(dirname "$0")/../.."
original=$(cd "${1:?Supply a built Valetudo JavaScript checkout}" && pwd)
test -f "$original/frontend/build/index.html"
test -d "$original/node_modules"
unset VALETUDO_SERVICE_FIXTURE VALETUDO_DEVICE_PATH VALETUDO_NTP_MODE VALETUDO_GATEWAY_PING \
      VALETUDO_ALLOW_REMOTE_MQTT VALETUDO_BIND_ADDRESS VALETUDO_RUST_UPDATE VALETUDO_EMBED_UI
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/rust/app/target}"
cargo build --locked --manifest-path rust/app/Cargo.toml
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/rust/checks" "$stage/rust/app/target/debug"
# The two clones have different checkout times. Compare identical bytes
# with the same mtime so sendFile validators are tested on equal inputs.
egg=backend/lib/webserver/middlewares/res/egg_term.html
cmp "$original/$egg" "$egg"
cp -Rp "$original/backend" "$stage/backend"
touch -r "$egg" "$stage/$egg"
for entry in frontend node_modules package.json; do
    ln -s "$original/$entry" "$stage/$entry"
done
ln -s "$PWD/rust/robot" "$stage/rust/robot"
ln -s "$CARGO_TARGET_DIR/debug/valetudo" "$stage/rust/app/target/debug/valetudo"
cp rust/checks/*.py rust/checks/original.cjs "$stage/rust/checks/"
cd "$stage"
for check in http_diff timer_diff map_diff vendor_smoke services_smoke updater_smoke live_smoke; do
    python3 -B "rust/checks/$check.py"
done
python3 -B rust/checks/mqtt_lifecycle.py --original
