#!/bin/sh
# Run from the original checkout. Requires cached crates and installed JS dependencies.
set -eu
cd "$(dirname "$0")/../.."
unset VALETUDO_EMBED_UI VALETUDO_SERVICE_FIXTURE VALETUDO_CONFIG_PATH VALETUDO_LOG_PATH VALETUDO_ASSETS PORT VALETUDO_PHOENIX_CYCLE_DATA
export VALETUDO_HUMAN_READABLE_SYSTEM_ID=valetudo-mock
python3 -B rust/checks/architecture.py --check
for crate in app drivers mqtt protocols robot services; do
    (
        cd "rust/$crate"
        echo "Checking $crate"
        cargo fmt --check
        cargo test --offline --locked
        cargo clippy --offline --locked --all-targets --all-features -- -D warnings
    )
done
(
    cd rust/drivers
    node --test tests/live.cjs
    for oracle in events roborock dreame viomi midea; do
        node "tests/$oracle.cjs" --check
    done
)
(
    cd rust/robot
    node tools/profiles.cjs --check
    for oracle in reference dispatch http_errors; do
        node "tests/$oracle.cjs" --check
    done
)
node rust/mqtt/tests/reference.cjs --check
node rust/mqtt/tests/wire.cjs
# Keep replay reports out of the source tree and leave the normal binary in place.
build_app() {
    cargo build --locked --offline --manifest-path rust/app/Cargo.toml "$@"
}
build_app --features replay
trap 'build_app' EXIT
python3 -B - <<'REPLAY'
from pathlib import Path
import json, shutil, subprocess, tempfile
with tempfile.TemporaryDirectory(dir="rust/app/target") as folder:
    shutil.copytree("rust/app-cases", Path(folder) / "rust/app-cases")
    # Only the temporary copy gets the current checkout's build identifiers.
    cases = Path(folder) / "rust/app-cases/http"
    version = next(cases.glob("*-get-valetudo-version.body"))
    recorded = json.loads(version.read_text())["commit"]
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    for case in cases.glob("*.toml"):
        case.write_text(case.read_text().replace(
            f'x-valetudo-commit-id = "{recorded}"', f'x-valetudo-commit-id = "{head}"'))
    metadata = Path("backend/lib/res/build_metadata.json")
    commit = json.loads(metadata.read_text()).get("commit", "unknown") if metadata.exists() else "unknown"
    version.write_text(version.read_text().replace(recorded, commit))
    binary = Path("rust/app/target/debug/valetudo").absolute()
    subprocess.run(["rust-anything", "app", "replay", folder, "--build", str(binary)], check=True)
REPLAY
trap - EXIT
build_app
# Backend-only verification works before the independent Wasm build.
VALETUDO_ASSETS="$PWD/frontend/build" python3 -B rust/checks/smoke.py
for check in live_smoke services_smoke updater_smoke vendor_smoke map_diff mqtt_smoke http_diff timer_diff rejection_diff; do
    python3 -B "rust/checks/$check.py"
done
python3 -B rust/checks/mqtt_lifecycle.py --original
