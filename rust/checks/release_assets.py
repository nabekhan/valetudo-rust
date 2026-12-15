"""Build local release assets after verifying the raw native package set."""

import hashlib
import json
import os
import subprocess
import sys
import tempfile
from datetime import datetime, timezone
from pathlib import Path

DIST = Path("/build/dist")
VARIANTS = ("armv7", "armv7-lowmem", "aarch64")


def checksum(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def pack(variant):
    raw = DIST / ("valetudo-" + variant)
    packed = raw.with_suffix(".upx")
    tool = ["qemu-arm", "/tools/upx"]
    with tempfile.TemporaryDirectory(dir=DIST) as folder:
        output = Path(folder) / packed.name
        restored = Path(folder) / raw.name
        subprocess.run([*tool, "-1", "-o", output, raw], check=True)
        subprocess.run([*tool, "-d", "-o", restored, output], check=True)
        if checksum(restored) != checksum(raw):
            raise ValueError("UPX round trip failed for " + variant)
        os.replace(output, packed)
    subprocess.run(
        [sys.executable, "-B", "rust/checks/target.py", variant, "--packed"], check=True
    )
    return {raw.name: checksum(raw), packed.name: checksum(packed)}


def main():
    index = json.loads((DIST / "valetudo-release.json").read_text())
    expected = {
        prefix + v for v in VARIANTS for prefix in ("valetudo-", "valetudo-guard-")
    }
    if set(index["sha256sums"]) != expected:
        raise ValueError("An all-target native index is required")
    for name, sha in index["sha256sums"].items():
        if checksum(DIST / name) != sha:
            raise ValueError("Stale package " + name)
    schema = Path("rust/app/openapi.json")
    if json.loads(schema.read_text())["info"]["version"] != index["version"]:
        raise ValueError("Schema version mismatch")
    assets = {}
    for variant in VARIANTS:
        assets.update(pack(variant))
    stamp = datetime.fromtimestamp(int(os.environ["SOURCE_DATE_EPOCH"]), timezone.utc)
    manifest = {
        "version": index["version"],
        "timestamp": stamp.isoformat(timespec="milliseconds").replace("+00:00", "Z"),
        "sha256sums": assets,
    }
    with tempfile.TemporaryDirectory(dir=DIST) as folder:
        for name, data in [
            ("valetudo.openapi.schema.json", schema.read_bytes()),
            (
                "valetudo_release_manifest.json",
                json.dumps(manifest, indent=2, sort_keys=True).encode(),
            ),
        ]:
            path = Path(folder) / name
            path.write_bytes(data)
            os.replace(path, DIST / name)


if __name__ == "__main__":
    main()
