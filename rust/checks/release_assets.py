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
        h = hashlib.sha256()
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
        return h.hexdigest()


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


def missing_asset(name):
    print(f"Missing release binary {name}", file=sys.stderr)


def manifest(folder, version, epoch, *, nightly=None, warn=missing_asset):
    """Build an inventory even for a partial local build. Packaging requires all six."""
    sums = {}
    for variant in VARIANTS:
        for suffix in ("", ".upx"):
            name = f"valetudo-{variant}{suffix}"
            try:
                sums[name] = checksum(folder / name)
            except FileNotFoundError:
                warn(name)
    stamp = datetime.fromtimestamp(epoch, timezone.utc)
    result = {
        "version": nightly or version,
        "timestamp": stamp.isoformat(timespec="milliseconds").replace("+00:00", "Z"),
        "sha256sums": sums,
    }
    if nightly:
        try:
            result["changelog"] = (
                (folder / "changelog_nightly.md").read_bytes().decode()
            )
        except FileNotFoundError:
            pass
    return result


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
    nightly = (
        os.environ["VALETUDO_REVISION"]
        if os.environ.get("VALETUDO_NIGHTLY") == "1"
        else None
    )
    release = manifest(
        DIST, index["version"], int(os.environ["SOURCE_DATE_EPOCH"]), nightly=nightly
    )
    if release["sha256sums"] != assets or len(assets) != 6:
        raise ValueError("Missing or changed release assets")
    with tempfile.TemporaryDirectory(dir=DIST) as folder:
        for name, data in [
            ("valetudo.openapi.schema.json", schema.read_bytes()),
            (
                "valetudo_release_manifest.json",
                json.dumps(release, indent=2, sort_keys=True).encode(),
            ),
        ]:
            path = Path(folder) / name
            path.write_bytes(data)
            os.replace(path, DIST / name)


if __name__ == "__main__":
    main()
