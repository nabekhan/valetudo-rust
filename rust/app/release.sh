#!/bin/sh
# Complete an all-target build using an explicit ARM Linux UPX tool.
set -eu
cd "$(dirname "$0")/../.."
: "${VALETUDO_UPX:?Set VALETUDO_UPX to an absolute path to a trusted static ARM Linux UPX executable}"
test -f "$VALETUDO_UPX"
out=$PWD/rust/app/target/cross
if [ "${VALETUDO_REBUILD:-0}" = 1 ]; then out=$PWD/rust/app/target/rebuild; fi
test -f "$out/dist/valetudo-release.json"
export VALETUDO_REVISION=$(git rev-parse HEAD)
export SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
docker run --rm --network none -v "$PWD:/src:ro" -v "$out/dist:/build/dist" \
    -v "$VALETUDO_UPX:/tools/upx:ro" -e VALETUDO_REVISION -e SOURCE_DATE_EPOCH -e VALETUDO_NIGHTLY \
    valetudo-targets:local python3 -B rust/checks/release_assets.py
