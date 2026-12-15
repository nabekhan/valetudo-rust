"""Compare local release contents with the pinned release workflow, offline."""

import hashlib
import json
import os
import re
import subprocess
import tempfile
from datetime import datetime, timezone
from pathlib import Path

import release_assets
from parity_inventory import PIN, ROOT, git


def manifest_cases(source, folder, assets, version):
    """Use identical partial inputs, with detached and missing Git metadata."""
    with tempfile.TemporaryDirectory(dir=folder.parent) as tmp:
        stage = Path(tmp)
        build = stage / "build"
        build.mkdir()
        (stage / "util").mkdir()
        script = stage / "util/build_release_manifest.js"
        script.write_bytes((source / "util/build_release_manifest.js").read_bytes())
        (stage / "package.json").write_bytes((source / "package.json").read_bytes())
        (stage / ".git").mkdir()
        revision = git(ROOT, "rev-parse", "HEAD")
        epoch = int(git(ROOT, "log", "-1", "--format=%ct"))
        # Tiny, distinct bytes prevent variant swaps from passing by accident.
        native = stage / "native"
        native.mkdir()
        files = {}
        for rel, name in assets.items():
            if not name.startswith("valetudo-"):
                continue
            path = build / rel
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(name.encode())
            (native / name).write_bytes(path.read_bytes())
            files[name] = path
        assert len(files) == 6
        for missing in [*files, None]:
            if missing:
                files[missing].unlink()
                (native / missing).unlink()
            for mode in ("stable", "detached", "no-head", "master"):
                head = stage / ".git/HEAD"
                if mode == "master":
                    head.write_text("ref: refs/heads/master\n")
                    branch = stage / ".git/refs/heads/master"
                    branch.parent.mkdir(parents=True, exist_ok=True)
                    branch.write_text(revision + "\n")
                elif mode == "no-head":
                    head.unlink(missing_ok=True)
                else:
                    head.write_text(revision + "\n")
                for root in (build, native):
                    notes = root / "changelog_nightly.md"
                    if mode in ("master", "stable"):
                        notes.write_text("Offline fixture — next build\n")
                    else:
                        notes.unlink(missing_ok=True)
                args = [] if mode == "stable" else ["nightly"]
                upstream = subprocess.run(
                    ["node", script, *args],
                    cwd=stage,
                    capture_output=True,
                    text=True,
                    check=True,
                    timeout=10,
                )
                expected = json.loads(
                    (build / "valetudo_release_manifest.json").read_text()
                )
                assert bool(upstream.stderr) == bool(missing)
                if missing:
                    assert missing in upstream.stderr
                nightly = (
                    None if not args else ("nightly" if mode == "no-head" else revision)
                )
                warnings = []
                actual = release_assets.manifest(
                    native, version, epoch, nightly=nightly, warn=warnings.append
                )
                assert warnings == ([missing] if missing else [])
                assert (
                    datetime.fromisoformat(
                        expected["timestamp"].replace("Z", "+00:00")
                    ).tzinfo
                    == timezone.utc
                )
                expected["timestamp"] = (
                    datetime.fromtimestamp(epoch, timezone.utc)
                    .isoformat(timespec="milliseconds")
                    .replace("+00:00", "Z")
                )
                assert expected == actual, (mode, missing)
            if missing:
                files[missing].write_bytes(missing.encode())
                (native / missing).write_bytes(missing.encode())
    print(
        "28 stable and nightly manifest comparisons with optional changelog and missing binaries"
    )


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
    nightly = os.environ.get("VALETUDO_NIGHTLY") == "1"
    manifest_cases(source, folder, assets, native["version"])
    for name, sha in native["sha256sums"].items():
        assert hashlib.sha256((folder / name).read_bytes()).hexdigest() == sha
    with tempfile.TemporaryDirectory(dir=folder.parent) as tmp:
        stage = Path(tmp)
        for rel, name in assets.items():
            if name in expected:
                dest = stage / "build" / rel
                dest.parent.mkdir(parents=True, exist_ok=True)
                dest.symlink_to(folder / name)
        args = ["node", source / "util/build_release_manifest.js"]
        if nightly:
            notes = folder / "changelog_nightly.md"
            if notes.exists():
                (stage / "build" / notes.name).write_bytes(notes.read_bytes())
            args.append("nightly")
        subprocess.run(args, cwd=stage, check=True)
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
    if nightly:
        assert upstream["version"] == PIN
        upstream["version"] = git(ROOT, "rev-parse", "HEAD")
    else:
        assert actual["version"] == native["version"]
    assert actual == upstream and set(actual["sha256sums"]) == expected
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
