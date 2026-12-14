#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
for scenario in shell log-range log-window assistant wifi failure reconnect fallback; do
    node tests/dom/shell.mjs "$scenario"
done
(
    cd target/assets
    node ../../tests/dom/map.mjs
    node ../../tests/dom/map.mjs local
    node ../../tests/dom/map.mjs limited
    node ../../tests/dom/map.mjs statusFailure
)
for scenario in dashboard standard high video layout concurrent unsupported feedback errors; do
    node tests/dom/controls.mjs "$scenario"
done
for scenario in full limited empty errors feedback snapshot maintenance resets video unavailable invalidVideo; do
    node tests/dom/device.mjs "$scenario"
done
node tests/dom/simulator.mjs
node tests/dom/setup-copy.mjs
for scenario in settings provision limited errors transactions polling license activation; do
    node tests/dom/setup.mjs "$scenario"
done
node tests/dom/setup-simulator.mjs

for scenario in editor notifications limited mobile races queries transactions layout failure; do
    node tests/dom/schedule.mjs "$scenario"
done
TZ=Asia/Kathmandu node tests/dom/schedule.mjs interactive
node tests/dom/schedule-simulator.mjs

for scenario in diagnostics logs race updater settings backup polling failure; do
    node tests/dom/admin.mjs "$scenario"
done
node tests/dom/admin-simulator.mjs
