#!/bin/sh
# The browser is built separately so all target packages embed identical bytes.
set -eu
cd "$(dirname "$0")/../.."
case "${1:-all}" in
    all) set -- armv7 armv7-lowmem aarch64 ;;
    armv7|armv7-lowmem|aarch64) ;;
    *) exit 2 ;;
esac
test -f rust/browser/target/assets/valetudo_bg.wasm
out=$PWD/rust/app/target/cross
if [ "${VALETUDO_REBUILD:-0}" = 1 ]; then out=$PWD/rust/app/target/rebuild; fi
mkdir -p "$out/dist"
image=valetudo-targets:local
docker build -t "$image" - < rust/app/Dockerfile.targets
export VALETUDO_REVISION=$(git rev-parse HEAD)
export SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
run_target() {
    network=$1
    shift
    docker run --rm --network "$network" -v "$PWD:/src:ro" -v "$out:/build" \
        -e VALETUDO_REVISION -e SOURCE_DATE_EPOCH -e VALETUDO_EMBED_UI=1 \
        -e CARGO_HOME=/build/cargo -e CARGO_TARGET_DIR=/build/target \
        -e CARGO_BUILD_JOBS=6 "$image" "$@"
}
for variant do
    case "$variant" in
        armv7*) target=armv7-unknown-linux-musleabihf ;;
        aarch64) target=aarch64-unknown-linux-musl ;;
    esac
    features=universal
    if [ "$variant" = armv7-lowmem ]; then features=universal,low-memory; fi
    run_target bridge cargo build --release --locked --manifest-path rust/app/Cargo.toml \
        --target "$target" --bins --no-default-features --features "$features"
    for name in valetudo valetudo-guard; do
        cp "$out/target/$target/release/$name" "$out/dist/$name-$variant"
    done
    run_target none python3 -B rust/checks/target.py "$variant"
done
run_target none python3 -B rust/checks/release_index.py "$@"
network=$(docker network create --internal "valetudo-tests-$$")
trap 'docker network rm "$network" >/dev/null' EXIT
for variant do
    docker run --rm --network "$network" --tmpfs /etc/miio \
        -v "$PWD:/src:ro" -v "$out/dist:/build/dist:ro" "$image" \
        python3 -B rust/checks/embedded_target.py "$variant"
done
