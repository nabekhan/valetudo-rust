#!/bin/sh
# Compare frozen fixtures against a combined Valetudo checkout with npm dependencies.
set -eu
port=$(cd "$(dirname "$0")/.." && pwd)
original=$(cd "${1:?Pass the path to the combined Valetudo checkout}/rust" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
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
