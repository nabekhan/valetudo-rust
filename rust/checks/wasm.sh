#!/bin/sh
# Run after verify.sh. Use the same release for both sides of each UI comparison.
set -eu
cd "$(dirname "$0")/../browser"
unset PYTHONOPTIMIZE VALETUDO_CONFIG_PATH VALETUDO_SERVICE_FIXTURE VALETUDO_ASSETS PORT
export VALETUDO_TEST_APP="$PWD/../app/target/dist/valetudo"
if [ ! -x "$VALETUDO_TEST_APP" ] || [ ! -f target/assets/valetudo_bg.wasm ]; then
    echo 'Build the package with sh rust/app/package.sh from the repository root first.' >&2
    exit 1
fi

# Check the on-disk bundle and exercise the pair downloaded from the executable.
sh tests/bundle.sh
node tests/dom/simulator.mjs --package
node tests/reference.mjs --check
node tests/video-reference.mjs --check

# These comparisons observe real simulator ticks. Keep them sequential.
for profile in desktop mobile; do
    node --disallow-code-generation-from-strings --frozen-intrinsics tests/dom/compare.mjs "$profile"
    node --disallow-code-generation-from-strings --frozen-intrinsics tests/dom/compare.mjs "$profile" navigation
    node --disallow-code-generation-from-strings --frozen-intrinsics tests/dom/compare.mjs "$profile" provision
    node --disallow-code-generation-from-strings --frozen-intrinsics tests/dom/compare.mjs "$profile" controls
    node --disallow-code-generation-from-strings --frozen-intrinsics tests/dom/compare.mjs "$profile" readonlyWifi
done
sh tests/dom/run.sh
node tests/dom/device.mjs directVideo
python3 -B ../checks/browser_vendor.py --package
python3 -B ../checks/camera_diff.py --package
