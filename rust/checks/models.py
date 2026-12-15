"""Replay a routed request for every upstream capability in both modes."""

import argparse
import copy
import json
import os
import shutil
import subprocess
import tempfile
from datetime import datetime, timezone
from pathlib import Path

from parity import candidate, read
from parity_inventory import CHECKS, ROOT, digest, discover, matrix, profiles


def requests(data):
    routes = read(ROOT / "rust/robot/tests/dispatch.json")
    available = matrix(data)
    names = sorted({cap["name"] for cap in data["catalog"]})
    for key, caps in available.items():
        if key.count("/") != 1:
            continue
        model, mode = key.split("/")
        for name in names:
            cap = available.get(key + "/" + name, {})
            choices = [
                r
                for r in routes
                if r["name"] == name
                and r["calls"]
                and r["resource"] not in ("properties", "presets")
            ]
            if name == "DuststreamingCapability":
                route = {"method": "GET", "resource": "properties", "body": None}
            else:
                use_get = name in (
                    "WifiConfigurationCapability",
                    "VoicePackManagementCapability",
                )
                route = next(
                    (
                        r
                        for r in choices
                        if r["method"] == ("GET" if use_get else "PUT")
                    ),
                    choices[0],
                )
            body = route["body"]
            if cap.get("presets"):
                body = {"name": cap["presets"][0]}
            if cap.get("quirks"):
                quirk = cap["quirks"][0]
                body = {"id": quirk["id"], "value": quirk["options"][0]}
            if name == "MapSegmentationCapability" and not model.startswith("Mock"):
                body = {
                    "action": "start_segment_action",
                    "segment_ids": ["2"],
                    "iterations": 1,
                }
            if name == "HighResolutionManualControlCapability":
                body = {"action": "enable"}
                route = dict(route, calls=[("enableManualControl", [])])
            case = {
                "model": model,
                "mode": mode,
                "name": name,
                "method": route["method"],
                "resource": route["resource"],
                "body": body,
                "supported": name in caps,
                "operations": [
                    op for op, _ in route.get("calls", [("getProperties", [])])
                ],
            }
            yield case
            if name in caps:
                for extra in routes:
                    if (
                        extra["name"] == name
                        and extra["method"] == "GET"
                        and extra["calls"]
                        and extra["resource"] in ("properties", "presets", "")
                        and (
                            route["method"] != "GET"
                            or extra["resource"] != route["resource"]
                        )
                    ):
                        read_case = dict(
                            case,
                            method="GET",
                            body=None,
                            resource=extra["resource"],
                            variant=extra["resource"] or "read",
                            operations=[op for op, _ in extra["calls"]],
                        )
                        yield read_case
                        if (
                            not extra["resource"]
                            and not model.startswith("Mock")
                            and name
                            in (
                                "DoNotDisturbCapability",
                                "MapSnapshotCapability",
                            )
                        ):
                            yield dict(read_case, variant="normalRead")
            if name in caps and name == "MopDockMopDryingTimeControlCapability":
                yield dict(case, variant="validDuration", body={"duration": "2h"})
            if (
                name in caps
                and name == "VoicePackManagementCapability"
                and model.startswith(("Dreame", "Viomi"))
            ):
                yield dict(case, variant="normalVoice")
                if model.startswith("Viomi"):
                    yield dict(case, variant="nullLanguage")
            if (
                model.startswith("Midea")
                and mode == "embedded"
                and name == "MapSegmentRenameCapability"
                and name in caps
            ):
                yield dict(case, variant="storedRooms")

            if name in caps and name in (
                "MopDockDryManualTriggerCapability",
                "MopDockCleanManualTriggerCapability",
            ):
                op = "stopDrying" if name.startswith("MopDockDry") else "stopCleaning"
                yield dict(
                    case, variant="stop", body={"action": "stop"}, operations=[op]
                )
            if name in caps and name == "BasicControlCapability":
                for action in ("stop", "pause", "home"):
                    yield dict(
                        case,
                        variant=action,
                        body={"action": action},
                        operations=[action],
                    )
                yield dict(
                    case, variant="invalid", body={"action": "invalid"}, operations=[]
                )
            if name in caps and any(
                model.startswith(vendor) and name in nameset
                for vendor, nameset in (
                    ("Roborock", ("MapSegmentRenameCapability", "MapResetCapability")),
                    ("Dreame", ("MapSegmentMaterialControlCapability",)),
                    (
                        "Viomi",
                        (
                            "MapSegmentEditCapability",
                            "MapSegmentRenameCapability",
                            "CombinedVirtualRestrictionsCapability",
                            "ZoneCleaningCapability",
                        ),
                    ),
                    (
                        "Midea",
                        (
                            "CombinedVirtualRestrictionsCapability",
                            "ZoneCleaningCapability",
                        ),
                    ),
                )
            ):
                loaded = copy.deepcopy(body)
                if model.startswith("Midea"):
                    for field in ("zones", "virtualWalls", "restrictedZones"):
                        for zone in loaded.get(field, []):
                            zone["points"] = {
                                "pA": {"x": 0, "y": 5},
                                "pB": {"x": 0, "y": 10},
                                "pC": {"x": 10, "y": 10},
                                "pD": {"x": 10, "y": 5},
                            }
                if model.startswith("Dreame"):
                    loaded["material"] = cap["properties"]["supportedMaterials"][0]
                yield dict(case, variant="loadedMap", body=loaded)


def upstream(stage, original, cases):
    for entry in ("backend", "node_modules"):
        (stage / entry).symlink_to(original / entry)
    fixtures = original / "backend/test/lib/robots"
    shutil.copy(
        fixtures / "roborock/res/map/S5_FW2008_with_segments.bin",
        stage / "roborock.bin",
    )
    shutil.copy(fixtures / "3irobotix/res/map/converted_3790.bin", stage / "viomi.bin")
    shutil.copy(ROOT / "rust/protocols/tests/midea.json", stage)
    (stage / "dreame.bin").write_text(
        read(ROOT / "rust/drivers/tests/dreame-frames.json")["iframe"]
    )
    tools = stage / "rust/robot/tools"
    tools.mkdir(parents=True, exist_ok=True)
    shutil.copy(ROOT / "rust/robot/tools/profiles.cjs", tools)
    shutil.copy(CHECKS / "model-reference.cjs", tools)
    (stage / "requests.json").write_text(json.dumps(cases))
    env = {
        "PATH": os.environ["PATH"],
        "TMPDIR": str(stage),
        "HOME": str(stage),
        "TZ": "UTC",
        "VALETUDO_LOG_PATH": str(stage / "log"),
        "VALETUDO_CONFIG_PATH": str(stage / "config"),
    }
    subprocess.run(
        ["node", tools / "model-reference.cjs"],
        cwd=stage,
        env=env,
        check=True,
        timeout=120,
    )


def wrong_vendors(stage, data):
    results = {}
    denied = read(stage / "denied.json")
    for vendor in ("roborock", "midea", "viomi", "dreame"):
        binary = ROOT / "rust/app/target/dist" / ("valetudo-" + vendor)
        expected = {
            m["implementation"]
            for m in data["models"]
            if not m["implementation"].lower().startswith(vendor)
        }
        if set(denied[vendor]) != expected:
            raise ValueError("Unexpected upstream vendor exports for " + vendor)
        for name in sorted(expected):
            with tempfile.TemporaryDirectory(dir=stage) as tmp:
                file = Path(tmp) / "config.json"
                file.write_text(
                    json.dumps(
                        {
                            "embedded": False,
                            "robot": {
                                "implementation": name,
                                "implementationSpecificConfig": {},
                            },
                        }
                    )
                )
                before = file.read_bytes(), file.stat().st_mtime_ns
                env = {
                    "PATH": os.environ["PATH"],
                    "HOME": tmp,
                    "PORT": "0",
                    "VALETUDO_CONFIG_PATH": str(file),
                }
                proc = subprocess.run(
                    [binary],
                    capture_output=True,
                    check=False,
                    text=True,
                    cwd=tmp,
                    env=env,
                    timeout=5,
                )
                error = proc.stderr.strip().removeprefix("Error: ")
                if (
                    proc.returncode <= 0
                    or json.loads(error) != denied[vendor][name]
                    or before != (file.read_bytes(), file.stat().st_mtime_ns)
                    or list(Path(tmp).iterdir()) != [file]
                ):
                    raise ValueError(
                        f"Unexpected selection or write by {vendor} for {name}"
                    )
                results[vendor + "/" + name] = {
                    "original": denied[vendor][name],
                    "rust": json.loads(error),
                    "configChanged": False,
                }
    return results


def normalize(row, request, start, end):
    # Validate generated fields before substituting stable tokens for comparison.
    if (
        request["name"].endswith("StatisticsCapability")
        and not request["resource"]
        and row["result"]
    ):
        for point in row["result"][1]:
            stamp = datetime.fromisoformat(point["timestamp"].replace("Z", "+00:00"))
            if not start <= stamp <= end:
                raise ValueError("Out-of-window statistics timestamp")
            point["timestamp"] = "<during replay>"
    if (
        request["model"].startswith("Dreame")
        and request["name"] == "HighResolutionManualControlCapability"
    ):
        for command, _ in row["wire"]:
            prop = command["params"][0]
            payload = json.loads(prop["value"])
            nonce = payload["random"]
            if type(nonce) is not int or not 0 <= nonce < 1000:
                raise ValueError("Invalid remote nonce")
            payload["random"] = "<0..999>"
            prop["value"] = json.dumps(payload, separators=(",", ":"))
    return row


def compare(stage, cases, inventory, start):
    originals, native = read(stage / "reference.json"), read(stage / "rust.json")
    if len(originals) != len(cases) or len(native) != len(cases):
        raise ValueError("Incomplete replay")
    results, absent, errors = {}, {}, []
    end = datetime.now(timezone.utc)
    for case, left, right in zip(cases, originals, native):
        key = "/".join(case[k] for k in ("model", "mode", "name"))
        variant = case.get("variant", "default")
        hooks = left.pop("hooks")
        if hooks:
            assert case["supported"] and left["result"]
            case["hooks"] = hooks
        bases = left.pop("bases")
        if bases:
            assert case["supported"] and left["result"][0] == 200
            case["bases"] = bases
        if case["supported"]:
            key = "behavior/" + key
            if not left["result"] or left["calls"] != case["operations"]:
                raise ValueError(
                    f"No upstream dispatch or unexpected operation for {key}: {left['calls']}"
                )
        else:
            for row in (left, right):
                if (
                    row["result"] is not None
                    or row["before"] != row["after"]
                    or row["wire"]
                    or row["host"]
                    or row["mapUpdates"]
                    or row.get("calls")
                ):
                    raise ValueError("Unexpected dispatch or side effect for " + key)
        if variant not in ("default", "invalid", "read") and left["result"][0] != 200:
            raise ValueError(f"Expected successful {variant} for {key}")
        if variant == "storedRooms" and len(left["host"]) != 1:
            raise ValueError("Missing atomic room replacement for " + key)
        if variant == "invalid":
            for row in (left, right):
                if (
                    row["result"] != [400, None]
                    or row["wire"]
                    or row["host"]
                    or row["mapUpdates"]
                    or row["before"] != row["after"]
                ):
                    raise ValueError("Invalid command had side effects for " + key)
        if case["model"].startswith("Viomi") and right.get("calls", [])[:1] == [
            "getVoiceLanguageFields"
        ]:
            # The HTTP adapter retains property presence from the same firmware read.
            right["calls"][0] = "getCurrentVoiceLanguage"
        if case["model"].startswith("Mock"):
            # The Rust simulator implements its HTTP routes directly.
            left.pop("calls")
        for row in (left, right):
            normalize(row, case, start, end)
        if digest(left) != digest(right):
            errors.append((key, variant, [k for k in left if left[k] != right.get(k)]))
        if not case["supported"]:
            absent[key] = {"request": case, "original": left, "rust": right}
            continue
        pair = results.setdefault(
            key,
            {
                "status": "completed",
                "reference": inventory[key]["reference"],
                "command": "python3 -B rust/checks/models.py",
                "fixture": "rust/checks/model-reference.cjs",
                "requests": {},
                "original": {},
                "rust": {},
            },
        )
        if variant in pair["requests"]:
            raise ValueError("Repeated variant " + key)
        pair["requests"][variant] = case
        pair["original"][variant], pair["rust"][variant] = left, right
    if set(results) != {key for key in inventory if key.startswith("behavior/")}:
        raise ValueError("Incomplete behavior inventory")
    return results, absent, errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    target = ROOT / "rust/app/target"
    parser.add_argument("--output", type=Path, default=target / "models.json")
    args = parser.parse_args()
    original = Path(os.environ["VALETUDO_ORIGINAL"])
    if not original.is_absolute() or args.output.resolve().is_relative_to(
        original.resolve()
    ):
        parser.error("Use an absolute original path and separate output")
    identity = candidate()
    inventory = discover(original)
    data = profiles(original)
    cases = list(requests(data))
    with tempfile.TemporaryDirectory(dir=target) as tmp:
        stage = Path(tmp)
        start = datetime.now(timezone.utc)
        upstream(stage, original, cases)
        env = dict(
            os.environ,
            CARGO_TARGET_DIR=str(target / "tests"),
            TZ="UTC",
            VALETUDO_MODEL_REPLAY=tmp,
        )
        subprocess.run(
            [
                "cargo",
                "test",
                "--locked",
                "--manifest-path",
                "rust/drivers/Cargo.toml",
                "--lib",
                "model_tests::model_replay",
                "--",
                "--exact",
            ],
            cwd=ROOT,
            env=env,
            check=True,
            timeout=300,
        )
        results, absent, errors = compare(stage, cases, inventory, start)
        denied = wrong_vendors(stage, data)
        if candidate() != identity or discover(original) != inventory:
            raise ValueError("Candidate or source changed during comparison")
        output = {
            "candidate": identity,
            "results": results,
            "unavailable": absent,
            "wrongVendor": denied,
            "differences": errors,
            "scope": "Each upstream vendor module is supplied alone to the original factory. "
            "Rust uses the corresponding local package. Simulator routes are direct. "
            "State includes ordered attributes and the count of map updates.",
        }
        args.output.write_text(json.dumps(output, separators=(",", ":")) + "\n")
        print(
            len(cases),
            "requests,",
            len(results),
            "behaviors,",
            len(absent),
            "unavailable,",
            len(denied),
            "wrong vendor,",
            len(errors),
            "differences",
        )
        if errors:
            raise SystemExit(str(errors[:5]))


if __name__ == "__main__":
    main()
