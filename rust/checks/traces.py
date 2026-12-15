"""Paired lifecycle replays. All sockets are loopback, files are disposable."""

import argparse
import http.client
import json
import os
import select
import shutil
import socket
import subprocess
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from pathlib import Path
from unittest.mock import patch

import http_diff
import map_diff
from mqtt_lifecycle import CONFIG, CONTROL, Broker, status
from parity import candidate, read
from parity_inventory import CHECKS, ROOT, digest, discover
from smoke import call, simulator
from vendor_smoke import packet, read_request


@contextmanager
def client(side, peer, folder):
    port = peer.getsockname()[1]
    if side == "original":
        with subprocess.Popen(
            ["node", CHECKS / "miio-replay.cjs", str(port)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
            cwd=folder,
        ) as proc:

            def request(data):
                proc.stdin.write(json.dumps(data) + "\n")
                proc.stdin.flush()
                if not select.select([proc.stdout], [], [], 6)[0]:
                    raise TimeoutError(data)
                return json.loads(proc.stdout.readline())

            try:
                yield request
            finally:
                proc.stdin.close()
                try:
                    assert proc.wait(timeout=4) == 0
                except subprocess.TimeoutExpired:
                    proc.kill()
                    raise
    else:
        config = folder / "settings.json"
        config.write_text(
            json.dumps(
                {
                    "embedded": False,
                    "robot": {
                        "implementation": "RoborockS7ValetudoRobot",
                        "implementationSpecificConfig": {
                            "deviceId": 9,
                            "localSecret": "29" * 16,
                            "cloudSecret": "2a" * 16,
                            "localPort": port,
                            "cloudPort": 0,
                            "uploadPort": 0,
                        },
                    },
                }
            )
        )
        with simulator(config) as api:

            def request(data):
                conn = http.client.HTTPConnection("127.0.0.1", api, timeout=6)
                try:
                    body = json.dumps(data["body"]) if "body" in data else None
                    conn.request(
                        data["method"],
                        "/api/v2/robot" + data["url"],
                        body,
                        {"Content-Type": "application/json"},
                    )
                    reply = conn.getresponse()
                    raw = reply.read()
                    return [reply.status, None if raw == b"OK" else json.loads(raw)]
                finally:
                    conn.close()

            yield request


def miio(side, folder):
    steps = []
    with (
        socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as peer,
        ThreadPoolExecutor(1) as pool,
    ):
        peer.bind(("127.0.0.1", 0))
        peer.settimeout(3)
        with client(side, peer, folder) as request:
            hello, endpoint = peer.recvfrom(64)
            assert hello == bytes.fromhex("21310020" + "ff" * 28)
            peer.sendto(packet(), endpoint)
            time.sleep(0.05)
            for action, reply in [
                ("pause", {"result": ["ok"]}),
                ("stop", {"error": {"code": -2, "message": "busy"}}),
                ("pause", {"result": ["ok"]}),
                (None, {"result": [{"state": 10, "battery": 61, "in_cleaning": 0}]}),
            ]:
                data = (
                    {
                        "method": "PUT",
                        "url": "/capabilities/BasicControlCapability",
                        "body": {"action": action},
                    }
                    if action
                    else {"method": "GET", "url": "/state/attributes"}
                )
                future = pool.submit(request, data)
                wire = []

                def receive(wire=wire):
                    message = read_request(peer, endpoint)
                    sequence = message.pop("id")
                    wire.append(message)
                    return sequence

                seq = receive()
                if not steps:
                    # Drop one reply and inject a signed but uncorrelated message.
                    peer.sendto(
                        packet({"id": seq + 1, "result": ["unexpected"]}), endpoint
                    )
                    retry = receive()
                    assert retry != seq
                    peer.sendto(
                        packet({"id": seq, "error": {"code": -1, "message": "late"}}),
                        endpoint,
                    )
                    seq = retry
                peer.sendto(packet(dict(reply, id=seq)), endpoint)
                steps.append(
                    {
                        "request": data,
                        "commands": wire,
                        "reply": reply,
                        "response": future.result(),
                    }
                )
            assert not select.select([peer], [], [], 0.6)[0], "unexpected extra command"
    assert [len(row["commands"]) for row in steps] == [2, 1, 1, 1]
    assert [row["response"][0] for row in steps] == [200, 500, 200, 200]
    assert steps[0]["commands"][0] == steps[0]["commands"][1]
    return steps


def stage_reference(folder):
    source = Path(os.environ["VALETUDO_ORIGINAL"])
    root = folder / "reference"
    (root / "rust/checks").mkdir(parents=True)
    shutil.copy(CHECKS / "original.cjs", root / "rust/checks")
    shutil.copytree(source / "backend", root / "backend", symlinks=True)
    for entry in ("frontend", "node_modules", "package.json"):
        (root / entry).symlink_to(source / entry)
    return root


@contextmanager
def mock_api(side, root, folder):
    if side == "original":
        with (
            patch.object(http_diff, "ROOT", root),
            http_diff.original(folder, "--dispatch-trace") as port,
        ):
            yield port
    else:
        settings = json.loads(
            (root / "backend/lib/res/default_config.json").read_text()
        )
        settings["embedded"] = False
        settings["robot"]["implementation"] = "MockValetudoRobot"
        for k in ("updater", "ntpClient", "networkAdvertisement", "mqtt"):
            settings[k]["enabled"] = False
        config = folder / "settings.json"
        config.write_text(json.dumps(settings))
        with (
            (folder / "rust.log").open("w") as log,
            patch.dict(os.environ, VALETUDO_TRACE_OUTPUT="1"),
            simulator(config, stdout=log) as port,
        ):
            yield port


class ResetBroker(Broker):
    def __init__(self, *args):
        super().__init__(*args)
        self.repeated = set()
        self.batches = []

    def read(self):
        if self.stream.peek(1)[:1] == b"\x82":
            before = self.filters
            self.filters = set()
            result = super().read()
            self.batches.append(len(self.filters))
            self.repeated.update(before.intersection(self.filters))
            self.filters.update(before)
            return result
        return super().read()


def broker_error(side, root, folder, code, *, reset=False, disable=False):
    with socket.socket() as listener, mock_api(side, root, folder) as port:
        listener.bind(("127.0.0.1", 0))
        listener.listen()
        listener.settimeout(9)
        config = json.loads(call(port, CONFIG))
        config["enabled"] = True
        config["identity"]["identifier"] = "unit"
        config["customizations"]["topicPrefix"] = "errors"
        connection = config["connection"]
        connection.update(host="127.0.0.1", port=listener.getsockname()[1])
        connection["authentication"]["credentials"].update(
            enabled=True, username="fixture-user", password="fixture-password"
        )
        call(port, CONFIG, body=config)
        peer = Broker(listener, "errors/unit/")
        try:
            if code in (1, 5):
                peer.peer.sendall(bytes([32, 2, 0, code]))
                expected = "disconnected"
            else:
                peer.connect()
                status(port, "ready")
                # Reserved and MQTT 5 AUTH inputs on an MQTT 3.1.1 fixture.
                peer.peer.sendall(bytes([code, 0]))
                expected = "ready" if code == 0 else "alert"
            deadline = time.monotonic() + 2
            while True:
                first = json.loads(call(port, "/api/v2/mqtt/status"))
                if first["stats"]["connection"]["errors"] == 1:
                    break
                assert time.monotonic() < deadline, (side, code, first)
                time.sleep(0.025)
            # mqtt.js can remain connected until the peer closes. rumqttc
            # drops its transport when poll() rejects the packet.
            assert first["state"] == (expected if side == "original" else "lost"), (
                side,
                code,
                first,
            )
            try:
                peer.peer.shutdown(socket.SHUT_WR)
            except OSError:
                if side != "rust":
                    raise
            while peer.stream.read(1024):
                pass
        finally:
            peer.close()
        final = status(port, "lost")["connection"]
        assert (
            final
            == first["stats"]["connection"]
            == {
                "connects": int(code in (0, 240)),
                "errors": 1,
                "reconnects": 0,
                "disconnects": 0,
            }
        )
        if disable:
            config["enabled"] = False
            call(port, CONFIG, body=config)
            reconnected = bool(select.select([listener], [], [], 5)[0])
            snapshot = json.loads(call(port, "/api/v2/mqtt/status"))
            assert json.loads(call(port, CONFIG))["enabled"] is False
            assert reconnected == (side == "original")
            assert snapshot["state"] == ("init" if reconnected else "disconnected")
            return {
                "whileDisabled": snapshot["state"],
                "reconnected": reconnected,
                "stats": snapshot["stats"]["connection"],
            }
        next_peer = (
            ResetBroker(listener, "errors/unit/")
            if reset
            else Broker(listener, "errors/unit/")
        )
        try:
            next_peer.connect(resumed=not reset and code in (0, 240))
            topics = sorted(next_peer.filters)
            repeated = []
            if reset:
                assert topics == sorted(peer.filters) and len(topics) == 11
                repeated = sorted(next_peer.repeated)
                assert repeated == (topics if side == "original" else [])
                assert next_peer.batches == (
                    [11] + [1] * 11 if side == "original" else [11]
                )
            recovered = status(port, "ready")["connection"]
            assert recovered == dict(
                final, connects=final["connects"] + 1, reconnects=1
            )
            config["enabled"] = False
            call(port, CONFIG, body=config)
            next_peer.shutdown()
            status(port, "disconnected")
        finally:
            next_peer.close()
        return {
            "input": code,
            "before_peer_close": first["state"],
            "topics": topics,
            "repeated": repeated,
            "reset": reset,
            "recovered": recovered,
            "after_peer_close": "lost",
            "connection": final,
        }


def mqtt(side, root, folder):
    with socket.socket() as listener, mock_api(side, root, folder) as port:
        listener.bind(("127.0.0.1", 0))
        listener.listen()
        listener.settimeout(9)
        config = json.loads(call(port, CONFIG))
        config["enabled"] = True
        config["identity"]["identifier"] = "unit"
        config["customizations"]["topicPrefix"] = "first"
        connection = config["connection"]
        connection.update(host="127.0.0.1", port=listener.getsockname()[1])
        connection["authentication"]["credentials"].update(
            enabled=True, username="fixture-user", password="fixture-password"
        )
        call(port, CONFIG, body=config)
        prefix = "first/unit/"
        denied = prefix + CONTROL + "/set"
        fan = "FanSpeedControlCapability/preset"
        result = []

        def sample(label, state):
            stats = status(port, state)
            expected_writes = ["turbo", "start", "pause"][
                : {
                    "denied and retained": 1,
                    "transport closed": 2,
                    "session resumed": 2,
                    "new grant": 3,
                    "disabled": 3,
                }[label]
            ]
            log = folder / f"{side}.log"
            deadline = time.monotonic() + 2
            while True:
                lines = log.read_text().splitlines() if log.exists() else []
                writes = [
                    line.removeprefix("DISPATCH ")
                    for line in lines
                    if line.startswith("DISPATCH ")
                ]
                if len(writes) >= len(expected_writes) or time.monotonic() > deadline:
                    break
                time.sleep(0.01)
            assert writes == expected_writes, (side, label, writes)
            attrs = json.loads(call(port, "/api/v2/robot/state/attributes"))
            result.append(
                {
                    "step": label,
                    "dispatches": writes,
                    "phase": state,
                    "received": stats["messages"]["count"]["received"],
                    "connection": stats["connection"],
                    "attributes": [
                        a
                        for a in attrs
                        if a["__class"]
                        in ("StatusStateAttribute", "PresetSelectionStateAttribute")
                    ],
                }
            )
            assert (
                result[-1]["received"]
                == {
                    "denied and retained": 3,
                    "transport closed": 4,
                    "session resumed": 4,
                    "new grant": 5,
                    "disabled": 5,
                }[label]
            )
            expected = {
                "denied and retained": "docked",
                "transport closed": "cleaning",
                "session resumed": "cleaning",
                "new grant": "paused",
                "disabled": "paused",
            }
            assert any(
                a["__class"] == "StatusStateAttribute" and a["value"] == expected[label]
                for a in attrs
            ), (label, attrs)

        first = Broker(listener, prefix, [denied])
        try:
            first.connect()
            result.append(
                {
                    "states": first.states.copy(),
                    "filters": sorted(first.filters),
                    "denied": [denied],
                }
            )
            first.command(CONTROL + "/set", "START")
            first.command("hass/unit_vacuum/command", "START", retain=True)
            first.command(fan + "/set", "turbo")
            first.wait(fan, b"turbo")
            sample("denied and retained", "ready")
            first.command("hass/unit_vacuum/command", "START")
            first.peer.shutdown(socket.SHUT_WR)
            sample("transport closed", "lost")
        finally:
            first.close()
        second = Broker(listener, prefix)
        try:
            assert second.client == first.client
            second.connect(resumed=True)
            sample("session resumed", "ready")
            result.append(
                {"states": second.states.copy(), "filters": sorted(second.filters)}
            )
            second.command(CONTROL + "/set", "PAUSE")
            second.wait(CONTROL, b"PAUSE")
            sample("new grant", "ready")
            config["enabled"] = False
            call(port, CONFIG, body=config)
            while second.read():
                pass
            deadline = time.monotonic() + 3
            while status(port, "disconnected")["connection"]["disconnects"] != 1:
                if time.monotonic() > deadline:
                    raise TimeoutError("disconnect not counted")
                time.sleep(0.025)
            sample("disabled", "disconnected")
            assert not second.filters and second.states[-4:] == [
                "init",
                "disconnected",
                "lost",
                "disconnected",
            ]
            result.append(
                {"states": second.states[-4:], "removed": sorted(second.removed)}
            )
        finally:
            second.close()
        if side == "original":
            (path,) = folder.glob("valetudo-oracle-*/config.json")
        else:
            path = folder / "settings.json"
        saved = read(path)["mqtt"]
        selection = {
            "enabled": saved["enabled"],
            "identifier": saved["identity"]["identifier"],
            "prefix": saved["customizations"]["topicPrefix"],
        }
        assert selection == {"enabled": False, "identifier": "unit", "prefix": "first"}
        result.append({"persisted": selection})
        return result


def native_test(crate, test, marker):
    env = dict(
        os.environ,
        VALETUDO_TRACE_OUTPUT="1",
        CARGO_TARGET_DIR=str(ROOT / "rust/app/target/tests"),
    )
    data = subprocess.check_output(
        [
            "cargo",
            "test",
            "--locked",
            "--manifest-path",
            f"rust/{crate}/Cargo.toml",
            test,
            "--",
            "--nocapture",
        ],
        cwd=ROOT,
        text=True,
        env=env,
        timeout=300,
    )
    (trace,) = [
        line[len(marker) + 1 :]
        for line in data.splitlines()
        if line.startswith(marker + " ")
    ]
    return json.loads(trace)


def clock(root):
    folder = root / "rust/services/tests"
    folder.mkdir(parents=True)
    source = ROOT / "rust/services/tests"
    shutil.copy(source / "scheduler.cjs", folder)
    fixture = read(source / "scheduler-input.json")
    original = json.loads(
        subprocess.check_output(
            ["node", folder / "scheduler.cjs"],
            cwd=root,
            input=json.dumps(fixture),
            text=True,
            timeout=15,
        )
    )
    rust = native_test(
        "services", "original_scheduler_clock_and_action_traces", "CLOCK"
    )
    return {
        "steps": fixture["steps"],
        "timers": digest(fixture["timers"]),
        "original": original,
        "rust": rust,
    }


def maps(model, sample, folder):
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as peer:
        output = map_diff.compare(model, sample, peer, folder / "map-settings.json")
    trace = output.pop("snapshots")
    assert all(len(items) == 2 for items in trace.values())
    return {
        **output,
        "damage": {
            "original": "parser rejects both inputs and preserves the map object",
            "rust": "upload accepts both inputs with HTTP 200 OK and preserves the full map including nonce",
        },
        "recovery": "fresh UUID, equal decoded map, room list and restrictions",
        **trace,
    }


def run(folder):
    root = stage_reference(folder)
    results = {}
    results["miio"] = {
        "sequence": [
            "drop first response",
            "unrelated reply",
            "retry with fresh ID",
            "late failure",
            "success",
            "firmware error",
            "normal command",
            "poll attributes",
            "quiet for 600 ms",
        ],
        **{side: miio(side, folder) for side in ("original", "rust")},
    }
    results["mqtt"] = {
        "commands": [
            "denied START",
            "retained START",
            "fan turbo",
            "allowed START then EOF",
            "resume",
            "PAUSE",
            "disable",
        ],
        **{side: mqtt(side, root, folder) for side in ("original", "rust")},
    }
    results["mqtt_publish"] = {
        "sequence": [
            "1 MiB then 1 MiB + 1",
            "drain",
            "retry",
            "duplicate",
            "changed",
            "offline",
        ],
        "original": json.loads(
            subprocess.check_output(
                ["node", CHECKS / "mqtt-window.cjs"], cwd=folder, timeout=15
            )
        ),
        "rust": native_test("mqtt", "publication_window_trace", "WINDOW"),
    }
    results["recovery"] = {
        "reference": "backend/lib/PhoenixManager.js:37-76",
        "original": json.loads(
            subprocess.check_output(
                ["node", CHECKS / "phoenix-replay.cjs"], cwd=folder, timeout=15
            )
        ),
        "rust": native_test("app", "interrupted_recovery_trace", "RECOVERY"),
    }
    results["updater_jobs"] = {
        "sequence": [
            "idle",
            "reject download and apply",
            "failed check",
            "failed download",
            "50% progress",
            "expire",
            "failed apply",
            "disable",
            "enable",
        ],
        "original": json.loads(
            subprocess.check_output(
                ["node", CHECKS / "updater-jobs.cjs"], cwd=folder, timeout=15
            )
        ),
        "rust": native_test("services", "updater_job_lifecycle", "UPDATER"),
    }
    assert len(results["updater_jobs"]["original"]) == 25
    results["clock"] = clock(root)
    for model, sample in [
        (
            "RoborockS7ValetudoRobot",
            "roborock/res/map/S6_FW2652_with_active_segment_and_no_mop_zone.bin",
        ),
        ("DreameD9ValetudoRobot", "dreame/res/map/z10_1056_virtual_restrictions.bin"),
        ("ViomiV8ValetudoRobot", "3irobotix/res/map/converted_3790.bin"),
    ]:
        results[model] = maps(model, sample, folder)
    return results


# Only witnessed transitions and endpoints are eligible for journal import.
# Source coordinates are relative to the tracker's immutable upstream pin.
SITES = {
    "miio": {
        "miio/MiioSocket.js": [52, 99, 109, 214, 217, 242, 252],
        "miio/RetryWrapper.js": [42, 58, 86, 134, 178, 212, 213],
        "robots/roborock/RoborockValetudoRobot.js": [234, 242],
    },
    "mqtt": {
        "mqtt/MqttController.js": [
            142,
            314,
            336,
            359,
            373,
            418,
            424,
            427,
            435,
            443,
            450,
            471,
            508,
            535,
            537,
            568,
            586,
            675,
            685,
            715,
            721,
        ]
    },
    "mqtt_publish": {},
    "updater_jobs": {
        "updater/Updater.js": [
            27,
            29,
            36,
            42,
            61,
            65,
            89,
            101,
            103,
            117,
            134,
            135,
            142,
            161,
            174,
            189,
            200,
        ]
    },
    "clock": {},
    "recovery": {},
    "DreameD9ValetudoRobot": {},
    "ViomiV8ValetudoRobot": {},
    "RoborockS7ValetudoRobot": {},
}
ROUTES = {
    "miio": [
        "GET /api/v2/robot/state/attributes",
        "PUT /api/v2/robot/capabilities/BasicControlCapability/",
    ],
    "mqtt": [
        "GET /api/v2/mqtt/status",
        "GET /api/v2/valetudo/config/interfaces/mqtt",
        "PUT /api/v2/valetudo/config/interfaces/mqtt",
    ],
}


def observations(inventory, traces):
    sites = {
        v["reference"]: key
        for key, v in inventory.items()
        if key.startswith("lifecycle/") and not key.startswith("lifecycle/replay/")
    }
    results = {}
    for name, files in SITES.items():
        ids = [
            sites[f"backend/lib/{path}:{line}"]
            for path, lines in files.items()
            for line in lines
        ]
        ids.append("lifecycle/replay/" + name)
        ids.extend("endpoint/" + route for route in ROUTES.get(name, []))
        for key in ids:
            if key in results:
                raise ValueError("Duplicate observation " + key)
            trace = traces[name]
            results[key] = {
                "command": "python3 -B rust/checks/traces.py",
                "fixture": name,
                "reference": inventory[key]["reference"],
                "status": "completed",
                "original": trace["original"],
                "rust": trace["rust"],
            }
    return results


def main():
    target = ROOT / "rust/app/target"
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=target / "traces.json")
    args = parser.parse_args()
    source = Path(os.environ["VALETUDO_ORIGINAL"])
    if not source.is_absolute() or args.output.resolve().is_relative_to(
        source.resolve()
    ):
        parser.error("Keep output separate from the absolute original checkout")
    identity = candidate()
    inventory = discover(source)
    subprocess.run(
        [
            "cargo",
            "build",
            "--locked",
            "--features",
            "replay",
            "--manifest-path",
            "rust/app/Cargo.toml",
        ],
        cwd=ROOT,
        env=dict(os.environ, CARGO_TARGET_DIR=str(target)),
        check=True,
    )
    with tempfile.TemporaryDirectory(dir=target) as tmp:
        traces = run(Path(tmp))
        with tempfile.TemporaryDirectory(dir=target) as sandbox:
            folder = Path(sandbox)
            root = stage_reference(folder)
            faults = {
                side: [
                    broker_error(side, root, folder, code, reset=reset)
                    for code, reset in [
                        (1, False),
                        (5, False),
                        (0, False),
                        (240, False),
                        (0, True),
                        (240, True),
                    ]
                ]
                for side in ("original", "rust")
            }
            outage = {
                side: broker_error(side, root, folder, 0, disable=True)
                for side in ("original", "rust")
            }
        for left, right in zip(faults["original"], faults["rust"]):
            assert left["topics"] == right["topics"]
            assert left["connection"] == right["connection"]
            assert left["recovered"] == right["recovered"]
            assert left["after_peer_close"] == right["after_peer_close"] == "lost"
        print(
            "MQTT before peer close",
            {
                side: [f["before_peer_close"] for f in rows]
                for side, rows in faults.items()
            },
        )
        print("MQTT after peer close: six matching lost states, filters and counters")
    results = observations(inventory, traces)
    differences = [
        k for k, v in traces.items() if digest(v["original"]) != digest(v["rust"])
    ]
    if candidate() != identity or discover(source) != inventory:
        raise ValueError("Candidate or upstream changed during replay")
    report = {
        "candidate": identity,
        "traces": traces,
        "transportDifferences": faults,
        "disableDuringOutage": outage,
        "results": results,
        "differences": differences,
        "scope": "MQTT compares granted commands, subscriptions, counters, state and teardown. "
        "The native simulator publishes extra status snapshots as recorded in mqtt/PORTING.md. "
        "Map checks compare the full decoded values and store hashes without random nonces.",
    }
    args.output.write_text(json.dumps(report, separators=(",", ":")) + "\n")
    if differences:
        raise ValueError("Mismatched traces " + str(differences))
    print(len(traces), "paired traces and", len(results), "observations matched")


if __name__ == "__main__":
    main()
