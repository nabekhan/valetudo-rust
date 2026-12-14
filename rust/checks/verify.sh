#!/bin/sh
# Preserve the upstream test selection and keep replay reports in temporary storage.
set -eu
cd "$(dirname "$0")/../.."
# Python assertions are part of the checks. The process tests run the
# executable under rust/app/target, so Cargo must build into that tree.
unset PYTHONOPTIMIZE CARGO_TARGET_DIR CARGO_BUILD_TARGET_DIR
unset VALETUDO_CONFIG_PATH VALETUDO_SERVICE_FIXTURE VALETUDO_LOG_PATH VALETUDO_ASSETS PORT VALETUDO_PHOENIX_CYCLE_DATA VALETUDO_EMBED_UI
export VALETUDO_HUMAN_READABLE_SYSTEM_ID=valetudo-mock
sh rust/checks/package.sh
sh rust/checks/backend.sh
(cd backend && node --test 'test/**/*_test.js')

# Exercise the release browser against a synthetic vendor after the normal binary is restored.
python3 -B rust/checks/browser_vendor.py

# Compare the supervised helper with the original Duststreamer manager.
python3 -B rust/checks/camera_diff.py
