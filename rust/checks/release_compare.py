"""Compare local release contents with the pinned release workflow, offline."""

import hashlib
import json
import os
import re
import subprocess
import tempfile
from datetime import datetime, timezone
from pathlib import Path

from parity_inventory import PIN, ROOT, git


def verify(folder, source):
    workflow = (source / ".github/workflows/release.yml").read_text()
    assets = dict(
        re.findall(
            r"'asset_path': './build/([^']+)',\s*'asset_name': '([^']+)'", workflow
        )
    )
    manifest = "valetudo_release_manifest.json"
    schema = "valetudo.openapi.schema.json"
    expected = {
        f"valetudo-{variant}{suffix}"
        for variant in ("armv7", "armv7-lowmem", "aarch64")
        for suffix in ("", ".upx")
    }
    assert set(assets.values()) == expected | {schema, manifest}
    assert (folder / schema).read_bytes() == (
        ROOT / "rust/app/openapi.json"
    ).read_bytes()
    native = json.loads((folder / "valetudo-release.json").read_text())
    for name, sha in native["sha256sums"].items():
        assert hashlib.sha256((folder / name).read_bytes()).hexdigest() == sha
    with tempfile.TemporaryDirectory(dir=folder.parent) as tmp:
        stage = Path(tmp)
        for rel, name in assets.items():
            if name in expected:
                dest = stage / "build" / rel
                dest.parent.mkdir(parents=True, exist_ok=True)
                dest.symlink_to(folder / name)
        subprocess.run(
            ["node", source / "util/build_release_manifest.js"], cwd=stage, check=True
        )
        upstream = json.loads((stage / "build" / manifest).read_text())
    actual = json.loads((folder / manifest).read_text())
    stamp = datetime.fromtimestamp(
        int(git(ROOT, "log", "-1", "--format=%ct")), timezone.utc
    )
    assert actual["timestamp"] == stamp.isoformat(timespec="milliseconds").replace(
        "+00:00", "Z"
    )
    assert re.fullmatch(
        r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z", upstream["timestamp"]
    )
    upstream["timestamp"] = actual["timestamp"]
    assert actual == upstream and set(actual["sha256sums"]) == expected
    assert actual["version"] == native["version"]
    return {
        name: hashlib.sha256((folder / name).read_bytes()).hexdigest()
        for name in assets.values()
    }


if __name__ == "__main__":
    reference = Path(os.environ["VALETUDO_ORIGINAL"])
    assert (
        reference.is_absolute()
        and git(reference, "rev-parse", "HEAD") == PIN
        and not git(reference, "status", "--porcelain")
    )
    target = ROOT / "rust/app/target"
    first = verify(target / "cross/dist", reference)
    assert first == verify(target / "rebuild/dist", reference)
    print(
        len(first),
        "release assets matched across independent builds and upstream layout",
    )
