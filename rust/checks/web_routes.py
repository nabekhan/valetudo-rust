"""Observe web endpoints on staged Node and native loopback processes."""

import http.client
import json
import os
import re
import shutil
import socket
import subprocess
import tempfile
import time
from contextlib import ExitStack, closing
from datetime import datetime, timezone
from pathlib import Path
from unittest.mock import patch
from uuid import UUID

import http_diff
import traces
from http_diff import request
from parity import candidate
from parity_inventory import ROOT, digest, discover
from service_routes import TARGET, encode, timestamp

COMMAND = "python3 -B rust/checks/web_routes.py"
STATE = "/api/v2/robot/state"
LOG = "/api/v2/valetudo/log/content"
CAP = "/api/v2/robot/capabilities/"


def stream(port, path, command, body):
    start = datetime.now(timezone.utc)
    with closing(http.client.HTTPConnection("127.0.0.1", port, timeout=6)) as conn:
        conn.request("GET", path + "/sse")
        with conn.getresponse() as response:
            assert response.status == 200
            assert (
                response.getheader("Content-Type") == "text/event-stream; charset=utf-8"
            )
            code, _, reason = request(port, "PUT", command, json.dumps(body))
            assert code == (400 if path == LOG else 200)
            data = bytearray()
            deadline = time.monotonic() + 6
            while b"\n\n" not in data:
                block = response.read1(65536)
                assert block and len(data) < 8_000_000 and time.monotonic() < deadline
                data.extend(block)
            event, payload = data.partition(b"\n\n")[0].decode().splitlines()
            assert payload.startswith("data: ")
            if path != LOG:
                return event, json.loads(payload[6:])
            match = re.fullmatch(r"data: \[([^\]]+)\] (.*)", payload)
            timestamp(match[1], start)
            action = body["action"]
            assert (
                match[2]
                == f'[WARN] Error while executing action "{action}" for Updater Error: {reason}'
            ), match[2]
            return event, match[2]


def system(path, data, side):
    if path.endswith("runtime/info"):
        assert data["pid"] > 0 and data["uptime"] >= 0
        assert isinstance(data["argv"], list) and isinstance(data["execArgv"], list)
        assert isinstance(data["execPath"], str) and data["execPath"]
        assert isinstance(data["env"], dict)
        if side == "rust":
            assert not data["env"] and data["versions"]["valetudo-services"]
        else:
            assert data["versions"]["node"] and data["env"]["PORT"]
        return sorted(data), data["uid"], data["gid"], data["phoenix"]
    assert data["uptime"] > 0 and data["hostname"]
    mem = data["mem"]
    assert (
        0 <= mem["free"] <= mem["total"]
        and 0 < mem["valetudo_current"] <= mem["valetudo_max"]
    )
    assert set(data["load"]) == {"1", "5", "15"} and min(data["load"].values()) >= 0
    assert data["cpus"]
    for core in data["cpus"]:
        usage = core["usage"]
        assert set(usage) in ({"busy", "idle"}, {"user", "sys", "nice", "idle", "irq"})
        assert all(0 <= v <= 100 for v in usage.values())
    return (
        sorted(data),
        data["arch"],
        data["hostname"],
        sorted(mem),
        mem["total"],
        len(data["cpus"]),
    )


def readbacks(side, port, revision):
    rows = {}
    for path in (
        "/_ssdp/valetudo.xml",
        "/api/v2/valetudo/",
        "/api/v2/valetudo/version",
        "/api/v2/system/host/info",
        "/api/v2/system/runtime/info",
        STATE,
        STATE + "/map",
    ):
        status, h, data = request(port, "GET", path)
        assert status == 200, path
        if path.startswith("/api/v2/system/"):
            data = system(path, data, side)
        elif path.endswith("version"):
            assert data["commit"] == revision
        elif path == STATE:
            nonce = data["map"]["metaData"].pop("nonce")
            assert UUID(nonce).version == 4
        elif path == STATE + "/map":
            assert data["metaData"].pop("nonce") == nonce
            assert data == rows["GET " + STATE][2]["map"]
        rows["GET " + path] = status, h.get("Content-Type"), data
    for path, action, target in [
        (STATE + "/attributes", "StateAttributesUpdated", None),
        (STATE, "StateUpdated", 1550),
        (STATE + "/map", "MapUpdated", 1660),
    ]:
        if target:
            command = CAP + "GoToLocationCapability"
            body = {"action": "goto", "coordinates": {"x": target, "y": 1200}}
        else:
            command = CAP + "FanSpeedControlCapability/preset"
            body = {"name": "high"}
        event, payload = stream(port, path, command, body)
        assert event == "event: " + action
        if target:
            current = payload["map"] if path == STATE else payload
            assert current["metaData"].pop("nonce") == nonce
            if path == STATE:
                assert all(e["type"] != "path" for e in current["entities"])
                after = request(port, "GET", STATE + "/map")[2]
                assert after["metaData"].pop("nonce") == nonce
                assert after["entities"][-1]["type"] == "path"
                rows["GET " + STATE + "/map"] += (after,)
            assert any(
                e["type"] == "predicted_path" and e["points"][-2:] == [target, 1200]
                for e in current["entities"]
            )
        else:
            assert payload == request(port, "GET", path)[2]
            assert any(a.get("value") == "high" for a in payload)
        rows["GET " + path + "/sse"] = event, payload
    rows["GET " + LOG + "/sse"] = [
        stream(port, LOG, "/api/v2/updater", {"action": a})
        for a in ("check", "apply", "download")
    ]
    return rows


def stream_lifecycle(side, root, folder):
    # The sixth subscriber evicts the oldest. Keep five attribute clients
    # and a log client open across SIGTERM to test both shutdown paths.
    with ExitStack() as sockets:
        server = (
            http_diff.original(folder, "--shutdown-trace")
            if side == "original"
            else traces.mock_api(side, root, folder)
        )
        with server as port:

            def subscribe(path):
                conn = sockets.enter_context(
                    closing(http.client.HTTPConnection("127.0.0.1", port, timeout=9))
                )
                conn.request("GET", path + "/sse")
                response = sockets.enter_context(conn.getresponse())
                assert (
                    response.status == 200
                    and response.getheader("Content-Type")
                    == "text/event-stream; charset=utf-8"
                )
                return response

            clients = [subscribe(STATE + "/attributes") for _ in range(6)]
            assert clients.pop(0).read(1) == b""
            started = time.monotonic()
            for response in clients:
                assert response.readline(64) == b": sse-keep-alive\n"
            assert 3 < time.monotonic() - started < 9
            log = subscribe(LOG)
        for response in clients:
            assert response.read(1) == b""
        # Log shutdown messages are runtime-specific but the stream must end.
        assert len(log.read(65536)) < 65536 and log.isclosed()
        with socket.socket() as peer:
            peer.settimeout(1)
            assert peer.connect_ex(("127.0.0.1", port)) != 0
    return {
        "evicted": 1,
        "heartbeats": len(clients),
        "finished": len(clients) + 1,
        "listener": "closed",
    }


def shutdown_cases(root, folder, inventory, results):
    lifecycle = {
        side: stream_lifecycle(side, root, folder) for side in ("original", "rust")
    }
    stopped = json.loads((folder / "shutdown.json").read_text())
    assert stopped == {
        "code": 0,
        "trace": [
            "scheduler/Scheduler",
            "webserver/RobotRouter",
            "webserver/ValetudoRouter",
        ],
    }
    assert lifecycle["original"] == lifecycle["rust"]
    sites = {
        v["reference"]: k
        for k, v in inventory.items()
        if k.startswith("lifecycle/backend/")
    }
    for path, lines in {
        "index": [27, 29, 39, 56],
        "lib/Valetudo": [246, 261, 266],
        "lib/scheduler/Scheduler": [29, 187, 191],
        "lib/webserver/WebServer": [175, 217, 220, 221, 224],
        "lib/webserver/RobotRouter": [145, 147],
        "lib/webserver/ValetudoRouter": [262, 264],
        "lib/webserver/middlewares/sse/SSEHub": [44, 46],
        "lib/webserver/middlewares/sse/SSEMiddleware": [
            27,
            36,
            43,
            47,
            60,
            102,
            106,
            109,
            110,
        ],
    }.items():
        for line in lines:
            ref = f"backend/{path}.js:{line}"
            results[sites[ref]] = {
                "reference": ref,
                "command": COMMAND,
                "status": "completed",
                "fixture": "Six subscriptions, eviction, heartbeat and graceful SIGTERM",
                **lifecycle,
            }


def main():
    source = Path(os.environ["VALETUDO_ORIGINAL"])
    identity = candidate()
    inventory = discover(source)
    results = {}
    errors = []
    revision = identity["revision"]
    epoch = subprocess.check_output(
        ["git", "log", "-1", "--format=%ct"], cwd=ROOT, text=True
    ).strip()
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
        env=dict(
            os.environ,
            CARGO_TARGET_DIR=str(TARGET),
            VALETUDO_REVISION=revision,
            SOURCE_DATE_EPOCH=epoch,
        ),
        check=True,
        cwd=ROOT,
    )

    def pair(route, left, right, fixture):
        key = "endpoint/" + route
        case = results.setdefault(
            key,
            {
                "reference": inventory[key]["reference"],
                "command": COMMAND,
                "fixture": fixture,
                "status": "completed",
                "original": [],
                "rust": [],
            },
        )
        for side, value in (("original", left), ("rust", right)):
            case[side].append(digest(encode(value)))
        if case["original"][-1] != case["rust"][-1]:
            print(route, "mismatch", len(case["original"]))
            errors.append([key, len(case["original"])])

    def observe(case, left, right):
        verb, path = case[:2]
        if path.startswith(CAP + "ObstacleImagesCapability/img/"):
            path = CAP + "ObstacleImagesCapability/img/:id"
        if path.rstrip("/") == CAP + "WifiConfigurationCapability":
            path = path.rstrip("/") + "/"
        route = verb + " " + path
        if verb == "GET" and path == "/robots.txt":
            route = "STATIC /"
        if verb == "GET" and path == "/fixture-missing-route.xyz":
            assert left[0] == right[0] == 404
            route = "GET *splat"
        if route in (
            "STATIC /",
            "GET *splat",
            "GET " + LOG,
            "GET /_killswitch/camera",
            "GET " + CAP + "ObstacleImagesCapability/img/:id",
            "GET " + CAP + "DuststreamingCapability/stream",
        ) or (
            verb == "PUT"
            and "endpoint/" + route in inventory
            and (
                path.startswith("/api/v2/valetudo/")
                or path
                in (
                    CAP + "WifiConfigurationCapability/",
                    "/api/v2/networkadvertisement/config",
                    "/api/v2/ntpclient/config",
                )
            )
        ):
            pair(
                route,
                (case, left),
                (case, right),
                "HTTP validation, range and media replay",
            )

    with tempfile.TemporaryDirectory(dir=TARGET) as tmp:
        folder = Path(tmp)
        root = traces.stage_reference(folder)
        (root / "rust/robot").symlink_to(ROOT / "rust/robot")
        metadata = root / "backend/lib/res/build_metadata.json"
        schema = root / "backend/lib/res/valetudo.openapi.schema.json"
        assert not metadata.is_symlink() and not schema.is_symlink()
        metadata.write_text(
            json.dumps(dict(json.loads(metadata.read_text()), commit=revision))
        )
        schema.unlink(missing_ok=True)
        with (
            patch.object(http_diff, "ROOT", root),
            patch.dict(
                os.environ,
                {
                    "PATH": os.environ["PATH"],
                    "HOME": tmp,
                    "TMPDIR": tmp,
                    "VALETUDO_ASSETS": str(root / "frontend/build"),
                },
                clear=True,
            ),
        ):
            with (
                http_diff.original(folder, "--stream-fixture") as js,
                traces.mock_api("rust", root, folder) as rust,
            ):
                left = readbacks("original", js, revision)
                right = readbacks("rust", rust, revision)
                assert left.keys() == right.keys()
                for route, value in left.items():
                    pair(
                        route,
                        value,
                        right[route],
                        "common identity, explicit attribute notification, updater warning and platform telemetry contract",
                    )
            shutdown_cases(root, folder, inventory, results)
            http_diff.compare_media(folder, observe)
            with (
                http_diff.original(folder) as js,
                traces.mock_api("rust", root, folder) as rust,
            ):
                observe(
                    ("GET", "/fixture-missing-route.xyz"),
                    request(js, "GET", "/fixture-missing-route.xyz"),
                    request(rust, "GET", "/fixture-missing-route.xyz"),
                )
                for case in http_diff.cases(js):
                    observe(case, request(js, *case), request(rust, *case))
            shutil.copyfile(ROOT / "rust/app/openapi.json", schema)
            with (
                patch.dict(os.environ, VALETUDO_OPENAPI="1"),
                http_diff.original(folder) as js,
                traces.mock_api("rust", root, folder) as rust,
            ):
                for asset in ("swagger-ui.css", "swagger-ui-bundle.js"):
                    path = "/swagger/" + asset
                    a, b = [request(p, "GET", path) for p in (js, rust)]
                    assert a[0] == b[0] == 200 and a[2]
                    pair("USE /swagger/", a[2], b[2], "Swagger CSS and JS")
    assert identity == candidate() and inventory == discover(source)
    (TARGET / "web.json").write_text(
        json.dumps({"candidate": identity, "results": results, "differences": errors})
        + "\n"
    )
    print(len(results), "web and shutdown checks,", len(errors), "differences")
    return int(bool(errors))


if __name__ == "__main__":
    raise SystemExit(main())
