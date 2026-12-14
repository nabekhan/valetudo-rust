#!/bin/sh
# Build the UI once, then package each chosen set of drivers independently.
set -eu
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="$PWD/target"
case "${1:-universal}" in
    all) set -- roborock dreame viomi midea universal ;;
    universal|roborock|dreame|viomi|midea) set -- "${1:-universal}" ;;
    *) echo 'Expected universal, roborock, dreame, viomi, midea or all' >&2; exit 2 ;;
esac
sh ../browser/build.sh
mkdir -p target/dist
stage=$(mktemp -d "$CARGO_TARGET_DIR/package.XXXXXX")
trap 'rm -rf "$stage"' EXIT
cargo build --locked --release --bin valetudo-guard --no-default-features --features "$1"
cp target/release/valetudo-guard "$stage/valetudo-guard"
mv "$stage/valetudo-guard" target/dist/valetudo-guard
export VALETUDO_EMBED_UI=1
for vendor do
    name=valetudo
    if [ "$vendor" != universal ]; then
        name="valetudo-$vendor"
    fi
    cargo build --locked --release --bin valetudo --no-default-features --features "$vendor"
    cp target/release/valetudo "$stage/$name"
    mv "$stage/$name" "target/dist/$name"
    printf 'Packaged %s/target/dist/%s\n' "$PWD" "$name"
done
