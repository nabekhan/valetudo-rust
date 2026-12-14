#!/bin/sh
# Compare frozen fixtures against a JavaScript Valetudo checkout with npm dependencies.
set -eu
port=$(cd "$(dirname "$0")/.." && pwd)
source_root=$(cd "${1:?Pass the path to the JavaScript Valetudo checkout}" && pwd)
export VALETUDO_ORIGINAL="$source_root"
tmp=$(mktemp -d "${TMPDIR:-/tmp}/references.XXXXXXXX")
trap 'rm -rf "$tmp"' EXIT
# Stage only the reference programs. The JavaScript checkout stays read-only.
original="$tmp/rust"
for entry in backend frontend node_modules; do
    test -d "$source_root/$entry"
    ln -s "$source_root/$entry" "$tmp/$entry"
done
for crate in services drivers protocols browser; do
    mkdir -p "$original/$crate/tests"
done
for file in services/tests/scheduler.cjs drivers/tests/miio_telemetry.cjs \
        drivers/tests/midea_telemetry.cjs drivers/tests/events.cjs drivers/tests/events.json \
        protocols/tests/map_oracle.cjs browser/tests/eliza-reference.mjs browser/tests/xm-reference.mjs browser/tests/original.mjs; do
    cp "$port/$file" "$original/$file"
done
compare() {
    expected=$1
    shift
    node "$@" > "$tmp/actual"
    cmp "$expected" "$tmp/actual"
}
cd "$original/services"
compare "$port/services/tests/scheduler-output.json" tests/scheduler.cjs < "$port/services/tests/scheduler-input.json"
cd "$original/drivers"
for name in RoborockS7 RoborockG10S DreameD9 DreameX40Ultra ViomiV8 ViomiV6; do
    model=${name}ValetudoRobot
    compare "$port/drivers/tests/reference/$model.jsonl" tests/miio_telemetry.cjs "$model"
done
compare "$port/drivers/tests/reference/midea.jsonl" tests/midea_telemetry.cjs
compare "$port/drivers/tests/reference/burst.json" tests/events.cjs --burst
cd "$original/protocols"
for mode in binary failures incremental; do
    compare "$port/protocols/tests/reference/$mode.jsonl" tests/map_oracle.cjs "$mode"
done
cd "$original/browser"
compare "$port/browser/tests/reference/eliza.json" tests/eliza-reference.mjs
compare "$port/browser/tests/reference/xm.bin" tests/xm-reference.mjs
echo "All reference outputs match."
