"""Seeded differential replay of simulator commands and their observable effects."""

import argparse
import json
import os
import random
import subprocess
import tempfile
import time
from functools import partial
from pathlib import Path
from unittest.mock import patch
from uuid import UUID

import traces
from http_diff import request
from parity import candidate
from parity_inventory import ROOT, digest, discover
from smoke import simulator
from traces import mock_api, stage_reference

TARGET = ROOT / "rust/app/target"
CAP = "/api/v2/robot/capabilities/"
TIMERS = "/api/v2/timers/"


def replay(folder, seed):
    root = stage_reference(folder)
    rng = random.Random(seed)
    cases = []
    with (
        mock_api("original", root, folder) as js,
        mock_api("rust", root, folder) as rs,
    ):
        keys = {}

        def exchange(method, route, body=None, *, create=False):
            row = {"route": method + " " + route, "body": body}
            for side, port in [("original", js), ("rust", rs)]:
                path = route.replace(":id", keys.get(side, ""))
                status, headers, data = request(
                    port, method, path, json.dumps(body) if body is not None else None
                )
                if isinstance(data, bytes):
                    data = data.decode()
                if create:
                    assert status == 200 and len(data) == 1
                    (key,) = data.keys()
                    assert UUID(key).version == 4
                    keys[side] = key
                    data = data[key]
                if (
                    route == TIMERS + ":id"
                    and method == "GET"
                    and status == 200
                    or create
                ):
                    assert data.pop("id") == keys[side]
                row[side] = [status, headers.get("Content-Type"), data]
            cases.append(row)

        for cap, field, valid in [
            ("CarpetSensorModeControl", "mode", "avoid"),
            ("AutoEmptyDockAutoEmptyIntervalControl", "interval", "normal"),
            ("SpeakerVolumeControl", "value", 45),
            ("ManualControl", "movementCommand", "rotate_clockwise"),
        ]:
            route = CAP + cap + "Capability/"
            base = {}
            exchange("GET", route + "properties")
            if cap == "ManualControl":
                base = {"action": "move"}
                exchange("PUT", route, dict(base, movementCommand=True))
                exchange("PUT", route, {"action": "enable"})
            if cap == "SpeakerVolumeControl":
                base = {"action": "set_volume"}
            values = [None, False, True, 0, 1, -3, "", [], [valid], {}, valid]
            rng.shuffle(values)
            for value in [*values, valid]:
                exchange("PUT", route, {**base, field: value})
                exchange("GET", route)
            if cap == "ManualControl":
                exchange("PUT", route, {"action": "disable"})
                exchange("GET", route)

        timer = {
            "enabled": False,
            "hour": 2,
            "minute": 4,
            "dow": [5, 1],
            "action": {"type": "full_cleanup"},
        }
        exchange("GET", TIMERS + "properties")
        exchange("POST", TIMERS, timer)
        exchange("GET", TIMERS, create=True)
        weekdays = [["5", 2, "1"], [6, False, 4, "2"], [3, 1, 0, 6, 3]]
        if seed != 40217:
            weekdays.extend(
                [
                    [5, "0x4", 3, "0b10", 1, "0o0"],
                    [3, 2, "bad", 1, 0],
                    [6, [1], None, [], 4],
                    [" 3 ", False, True, "1"],
                ]
            )
            for _ in range(16):
                weekdays.append(
                    rng.sample([False, None, 0, 5, 4, 3, "1", 2, "4", "bad", []], k=7)
                )
        if seed >= 40220:
            weekdays.extend(
                [
                    ["0x1000000000000081", "0x1000000000000000"],
                    ["0x1" + "0" * 32 + "81", "0x1" + "0" * 34],
                    ["0x1" + "0" * 256, "1e308"],
                    ["Infinity", 1],
                    [2, "-Infinity"],
                    ["1e999", 2],
                    [2, "\u00851"],
                    ["+Infinity", 3],
                    ["inf", 4],
                    ["infinity", 4],
                    [3, "\ufeff1"],
                ]
            )
        if seed >= 40222:
            invalid = {"toString": None}
            weekdays.extend(
                [
                    [invalid],
                    [1, invalid],
                    [1, {}],
                    [1, [invalid]],
                    [1, [2, invalid]],
                    [1, {"nested": invalid}],
                    [1, {"valueOf": 0}],
                ]
            )
        for days in weekdays:
            exchange("PUT", TIMERS + ":id", dict(timer, dow=days))
            exchange("GET", TIMERS + ":id")
        exchange("DELETE", TIMERS + ":id")
        exchange("GET", TIMERS + ":id")
        exchange("GET", TIMERS)
        voice = CAP + "VoicePackManagementCapability/"
        exchange("GET", voice + "properties")
        exchange("PUT", voice, {"action": "download", "url": True, "language": None})
        time.sleep(13.4)
        exchange("GET", voice)
    return cases


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seed", type=int, default=40217)
    parser.add_argument(
        "--baseline-binary",
        type=Path,
        help="Replay another build without generating importable candidate observations.",
    )
    args = parser.parse_args()
    source = Path(os.environ["VALETUDO_ORIGINAL"])
    inventory = discover(source)
    identity = candidate()
    if args.baseline_binary:
        binary = args.baseline_binary.resolve(strict=True)
    else:
        subprocess.run(
            [
                "cargo",
                "build",
                "--locked",
                "--manifest-path",
                "rust/app/Cargo.toml",
                "--bin",
                "valetudo",
            ],
            cwd=ROOT,
            env=dict(os.environ, CARGO_TARGET_DIR=str(TARGET)),
            check=True,
        )
        binary = TARGET / "debug/valetudo"
    with (
        tempfile.TemporaryDirectory(dir=TARGET) as folder,
        patch.object(traces, "simulator", partial(simulator, binary=binary)),
    ):
        rows = replay(Path(folder), args.seed)
    assert identity == candidate() and inventory == discover(source)
    results = {}
    failed = []
    for row in rows:
        key = "endpoint/" + row["route"]
        case = results.setdefault(
            key,
            {
                "fixture": str(args.seed),
                "command": f"python3 -B rust/checks/hunt.py --seed {args.seed}",
                "reference": inventory[key]["reference"],
                "status": "completed",
                "original": [],
                "rust": [],
            },
        )
        for side in ("original", "rust"):
            case[side].append([row["body"], row[side]])
        if digest(row["original"]) != digest(row["rust"]):
            failed.append(row)
            print(row)
    report = {
        "candidate": identity,
        "seed": args.seed,
        "results": results,
        "failures": failed,
        "steps": rows,
    }
    if args.baseline_binary:
        report.pop("candidate")
        report.pop("results")
        path = TARGET / f"baseline-{args.seed}.json"
    else:
        path = TARGET / f"hunt-{args.seed}.json"
    path.write_text(json.dumps(report) + "\n")
    print(len(rows), "requests per side,", len(failed), "differences")
    return int(bool(failed))


if __name__ == "__main__":
    raise SystemExit(main())
