#!/bin/sh
# Differential test harness for separate Rust and upstream checkouts.
set -eu
cd "$(dirname "$0")/../.."
original=$(cd "${1:?Supply a built Valetudo JavaScript checkout}" && pwd)
test -f "$original/frontend/build/index.html"
test -d "$original/node_modules"
python3 -B rust/checks/architecture.py --check --original "$original"
unset VALETUDO_PROCESS_LIMITS VALETUDO_TRANSPORT_PATH VALETUDO_SERVICE_FIXTURE VALETUDO_DEVICE_PATH VALETUDO_NTP_MODE VALETUDO_GATEWAY_PING \
      VALETUDO_ALLOW_REMOTE_MQTT VALETUDO_BIND_ADDRESS VALETUDO_RUST_UPDATE VALETUDO_EMBED_UI
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/rust/app/target}"
cargo build --locked --manifest-path rust/app/Cargo.toml
stage=$(mktemp -d "${TMPDIR:-/tmp}/upstream.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT
python3 -B rust/checks/parity.py matrix --original "$original" --state "$stage/parity.json"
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
cp rust/checks/*.py rust/checks/*.cjs "$stage/rust/checks/"
if [ "${VALETUDO_EXTENDED_DIFF:-0}" = 1 ]; then
    sh rust/browser/build.sh
    ln -s "$PWD/rust/browser" "$stage/rust/browser"
fi
commit=$(git rev-parse HEAD)
cd "$stage"
for check in http_diff timer_diff map_diff vendor_smoke services_smoke updater_smoke live_smoke; do
    python3 -B "rust/checks/$check.py"
done
python3 -B rust/checks/mqtt_lifecycle.py --original
if [ "${VALETUDO_EXTENDED_DIFF:-0}" = 1 ]; then
    # Replay compares version headers byte for byte. Use a common build ID
    # only for this temporary reference process.
    node -e '
        const fs = require("node:fs");
        const path = "backend/lib/res/build_metadata.json";
        if (!fs.lstatSync(path).isFile()) throw Error("Expected regular build metadata");
        const metadata = JSON.parse(fs.readFileSync(path));
        metadata.commit = process.argv[1];
        fs.writeFileSync(path, JSON.stringify(metadata));
    ' "$commit"
    python3 -B rust/checks/rejection_diff.py
    python3 -B rust/checks/camera_diff.py play error exit silent stubborn shutdown bind-failure spawn-failure
fi
