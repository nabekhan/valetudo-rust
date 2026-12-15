"""Combine revision-bound observations, plus first boot on both local builds."""

import argparse
import json
import os
import subprocess
from pathlib import Path

import device_config
from parity import candidate, read
from parity_inventory import ROOT, digest, discover, leaves

TARGET = ROOT / "rust/app/target"
SIDES = ("original", "rust")


def defaults(source):
    for build, profile in [("development", "debug"), ("release", "release")]:
        command = [
            "cargo",
            "build",
            "--locked",
            "--manifest-path",
            "rust/app/Cargo.toml",
            "--bin",
            "valetudo",
        ]
        if build == "release":
            command.append("--release")
        subprocess.run(
            command,
            cwd=ROOT,
            check=True,
            env=dict(os.environ, CARGO_TARGET_DIR=str(TARGET)),
        )
        original, rust = device_config.compare(
            TARGET / profile / "valetudo", source, build, None
        )
        before, after = dict(leaves(original)), dict(leaves(rust))
        if before.keys() != after.keys():
            raise ValueError("Mismatched first-boot settings")
        for path, value in before.items():
            # All values, including default account fields, stay local.
            yield (
                "config/" + build + path,
                {
                    "original": digest(value),
                    "rust": digest(after[path]),
                    "command": "python3 -B rust/checks/sweep.py",
                    "fixture": profile + " first boot",
                    "status": "completed",
                },
            )


def collect(source, files):
    identity = candidate()
    inventory = discover(source)
    results = {}

    def add(key, case):
        if (
            not case.get("command")
            or not case.get("fixture")
            or case.get("status") != "completed"
        ):
            raise ValueError("Incomplete observation " + key)
        if (
            case.get("original") is None
            or case.get("rust") is None
            or digest(case["original"]) != digest(case["rust"])
        ):
            raise ValueError("Unresolved observation " + key)
        item = results.setdefault(
            key,
            {
                "status": "completed",
                "fixture": [],
                "command": [],
                "reference": inventory[key]["reference"],
                "original": [],
                "rust": [],
            },
        )
        item["fixture"].append(case["fixture"])
        item["command"].append(case["command"])
        for side in SIDES:
            item[side].append(digest(case[side]))

    for key, case in defaults(source):
        add(key, case)
    for path in files:
        report = read(path)
        if (
            report["candidate"] != identity
            or report.get("failures")
            or report.get("differences")
        ):
            raise ValueError("Mismatched or stale batch " + path.name)
        for key, case in report["results"].items():
            add(key, case)
            if not key.startswith("behavior/"):
                continue
            # A model observation reaches the concrete capability through a
            # routed request on each side. Reuse that witness for the export
            # and the exact endpoint. Base exports need a checked prototype
            # and a corresponding routed read on the concrete implementation.
            for variant, request in case["requests"].items():
                name = request["name"]
                if not request["supported"] or key != "/".join(
                    ["behavior", request["model"], request["mode"], name]
                ):
                    raise ValueError("Unexpected capability " + key)
                resource = request["resource"]
                if (
                    resource == "brush/main"
                    and name == "ConsumableMonitoringCapability"
                ):
                    resource = ":type{/:sub_type}"
                endpoint = f"endpoint/{request['method']} /api/v2/robot/capabilities/{name}/{resource}"
                evidence = {
                    "fixture": key + "#" + variant,
                    "command": case["command"],
                    "status": "completed",
                    **{side: case[side][variant] for side in SIDES},
                }
                if all(evidence[side]["result"] is not None for side in SIDES):
                    add(endpoint, evidence)
                    add("export/" + name, evidence)
                    for base in request.get("bases", []):
                        expected = {
                            "PresetSelectionCapability": "presets",
                            "ValetudoBasedCapability": "properties",
                        }[base]
                        if resource != expected or request["method"] != "GET":
                            raise ValueError("Unexpected base-class route " + key)
                        add("export/" + base, evidence)

    for item in results.values():
        item["command"] = " && ".join(dict.fromkeys(item["command"]))
        item["fixture"] = ", ".join(item["fixture"])
    if candidate() != identity or discover(source) != inventory:
        raise ValueError("Source changed during collection")
    return {"candidate": identity, "results": results}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("observations", nargs="*", type=Path)
    args = parser.parse_args()
    source = Path(os.environ["VALETUDO_ORIGINAL"])
    if not source.is_absolute():
        parser.error("VALETUDO_ORIGINAL must be absolute")
    files = [path.resolve(strict=True) for path in args.observations]
    if len(set(files)) != len(files):
        parser.error("Repeated observations file")
    report = collect(source, files)
    (TARGET / "sweep.json").write_text(json.dumps(report, separators=(",", ":")) + "\n")
    print(len(report["results"]), "observed cases")
