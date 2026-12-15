"""Observe service routes on two isolated, network-disabled simulators."""

import json
import os
import subprocess
import tempfile
from datetime import datetime, timezone
from functools import partial
from pathlib import Path
from unittest.mock import patch
from uuid import UUID

import timer_diff
import traces
from http_diff import request
from parity import candidate
from parity_inventory import ROOT, digest, discover
from smoke import simulator

TARGET = ROOT / "rust/app/target"
EVENT = "events/:id"
COMMAND = "python3 -B rust/checks/service_routes.py"


def timestamp(value, start):
    parsed = datetime.fromisoformat(value.replace("Z", "+00:00"))
    assert start <= parsed <= datetime.now(timezone.utc)
    return "<during fixture>"


def service(port, configured_port, start):
    rows = {}
    events = {}
    state_time = None

    def exchange(route, body=None, *, key="mop_attachment_reminder"):
        nonlocal state_time
        method = "GET" if body is None else "PUT"
        path = "/api/v2/" + route
        code, headers, data = request(
            port,
            method,
            path.replace(":id", key),
            None if body is None else json.dumps(body),
        )
        if isinstance(data, bytes):
            data = data.decode()
        if route.startswith("events") and code == 200:
            for event in data if isinstance(data, list) else [data]:
                identity = event["id"]
                if route != "events/":
                    assert identity == key
                stamp = event["timestamp"]
                assert events.setdefault(identity, stamp) == stamp
                event["timestamp"] = timestamp(stamp, start)
                if len(identity) == 36:
                    assert UUID(identity).version == 4
                    event["id"] = list(events).index(identity)
        if route == "updater/state":
            stamp = data["timestamp"]
            if state_time is None:
                state_time = stamp
            assert stamp == state_time
            data["timestamp"] = timestamp(stamp, start)
        if route == "ntpclient/status":
            data["state"]["timestamp"] = timestamp(data["state"]["timestamp"], start)
            data["robotTime"] = timestamp(data["robotTime"], start)
        if route == "networkadvertisement/properties":
            assert data["port"] == configured_port
            data["port"] = "<configured port>"
        rows.setdefault("endpoint/" + method + " " + path, []).append(
            [
                key if ":id" in path else None,
                body,
                code,
                headers.get("Content-Type"),
                data,
            ]
        )
        return code, data

    for route in (
        "robot/",
        "robot/properties",
        "robot/capabilities/",
        "robot/state/attributes",
        "mqtt/properties",
        "ntpclient/config",
        "ntpclient/status",
        "networkadvertisement/config",
        "networkadvertisement/properties",
        "valetudo/config/customizations",
        "valetudo/config/duststreaming",
        "valetudo/config/interfaces/http/auth/basic",
        "valetudo/log/level",
    ):
        assert exchange(route)[0] == 200
    assert exchange("events/")[0] == 200
    assert exchange(EVENT, key="missing")[0] == 404
    assert exchange(EVENT + "/interact", {"interaction": True}, key="missing")[0] == 404
    initial = exchange(EVENT)
    assert initial[0] == 200 and initial[1]["processed"] is False
    for value in (True, 1, [], {}, False, 0, "", None, "bad"):
        exchange(EVENT + "/interact", {"interaction": value})
        assert exchange(EVENT) == initial
    assert exchange(EVENT + "/interact", {"interaction": "ok"})[0] == 200
    done = exchange(EVENT)
    assert done[1]["processed"] is True
    for value in (True, False, "ok"):
        exchange(EVENT + "/interact", {"interaction": value})
        assert exchange(EVENT) == done
    exchange("events/")
    disabled = exchange("updater/state")
    assert disabled[1]["__class"] == "ValetudoUpdaterDisabledState"
    for action in ("unknown", "download", "apply", "check"):
        assert exchange("updater/", {"action": action})[0] == 400
        assert exchange("updater/state") == disabled
    current = exchange("updater/config")
    for provider in ("unknown", False, "github_nightly", "github"):
        expected = 200 if provider in ("github_nightly", "github") else 400
        assert exchange("updater/config", {"updateProvider": provider})[0] == expected
        if expected == 200:
            current = (200, {"updateProvider": provider})
        assert exchange("updater/config") == current
    return rows


def encode(row):
    return json.dumps(row, sort_keys=True, default=lambda b: {"bytes": b.hex()})


def main():
    original = Path(os.environ["VALETUDO_ORIGINAL"])
    identity = candidate()
    inventory = discover(original)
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
        check=True,
        cwd=ROOT,
        env=dict(os.environ, CARGO_TARGET_DIR=str(TARGET)),
    )
    batches = {}
    with (
        tempfile.TemporaryDirectory(dir=TARGET) as tmp,
        patch.object(
            traces, "simulator", partial(simulator, binary=TARGET / "debug/valetudo")
        ),
    ):
        folder = Path(tmp)
        root = traces.stage_reference(folder)
        config = json.loads((root / "backend/lib/res/default_config.json").read_text())
        for side in ("original", "rust"):
            start = datetime.now(timezone.utc)
            with traces.mock_api(side, root, folder) as port:
                rows = service(
                    port,
                    port if side == "original" else config["webserver"]["port"],
                    start,
                )
                rows["endpoint/PUT /api/v2/timers/:id/action"] = timer_diff.exercise(
                    port
                )
                batches[side] = rows
    assert identity == candidate() and inventory == discover(original)
    assert batches["original"].keys() == batches["rust"].keys()
    results = {}
    differences = []
    for key, left in batches["original"].items():
        right = batches["rust"][key]
        assert len(left) == len(right) > 0

        for i, (x, y) in enumerate(zip(left, right)):
            if encode(x) != encode(y):
                differences.append([key, i])
                print(key, i, "response mismatch")
        results[key] = {
            "command": COMMAND,
            "status": "completed",
            "reference": inventory[key]["reference"],
            "fixture": "isolated mock, ordered readbacks",
            "original": [digest(encode(x)) for x in left],
            "rust": [digest(encode(y)) for y in right],
        }
    (TARGET / "services.json").write_text(
        json.dumps(
            {"candidate": identity, "results": results, "differences": differences}
        )
        + "\n"
    )
    print(len(results), "endpoints,", len(differences), "differences")
    return int(bool(differences))


if __name__ == "__main__":
    raise SystemExit(main())
