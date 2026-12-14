"""Exercise original TimerRouter + Scheduler and the Rust app on isolated simulators."""

import http.client
import re
import json
import tempfile
import time
from pathlib import Path

from http_diff import original, request
from smoke import ROOT, simulator


TIMERS = "/api/v2/timers"
ATTRIBUTES = "/api/v2/robot/state/attributes"


def preset(kind, value):
    return {"type": kind + "_control", "params": {"value": value}}


def exercise(port):
    body = {
        "enabled": False, "hour": 0, "minute": 15, "dow": [6, 1, 4],
        "action": {"type": "full_cleanup"},
    }
    assert request(port, "POST", TIMERS, json.dumps(body))[0] == 200
    timers = request(port, "GET", TIMERS)[2]
    assert len(timers) == 1
    key = next(iter(timers))
    path = TIMERS + "/" + key
    trace = []

    def observe(method, suffix="", payload=None):
        status, headers, data = request(
            port, method, path + suffix, None if payload is None else json.dumps(payload)
        )
        if method == "GET" and status == 200:
            assert data.pop("id") == key
        trace.append((method, suffix, status, headers, data))
        return status

    def execute(action, presets, wait=False):
        definition = dict(body, action=action, pre_actions=presets)
        assert observe("PUT", payload=definition) == 200
        observe("GET")
        start = time.monotonic()
        observe("PUT", "/action", {"action": "execute_now"})
        # The delay belongs after successful presets, including before a
        # segment action that subsequently rejects its empty room list.
        if wait:
            assert time.monotonic() - start >= 4.9
        attrs = request(port, "GET", ATTRIBUTES)[2]
        trace.append([a for a in attrs if a["__class"] in (
            "StatusStateAttribute", "PresetSelectionStateAttribute"
        )])

    observe("PUT", "/action", {"action": "unknown"})
    for invalid in [
        {"action": {"type": "unknown"}},
        {"action": {"type": "segment_cleanup"}},
        {"pre_actions": [None]},
        {"pre_actions": [{"type": "fan_speed_control"}]},
        {"hour": "0"}, {"dow": None}, {"minute": False},
    ]:
        observe("PUT", payload=dict(body, **invalid))
        observe("GET")

    full = body["action"]
    empty = {"type": "segment_cleanup", "params": {"segment_ids": []}}
    rooms = {"type": "segment_cleanup", "params": {
        "segment_ids": ["bar_id", "foo_id"], "iterations": 2, "custom_order": True,
    }}
    execute(empty, [])
    execute(full, [preset("fan_speed", "invalid")])
    execute(full, [preset("fan_speed", "low"), preset("water_usage", "invalid")])
    execute(full, [preset("fan_speed", "high"), {"type": "water_usage_control", "params": {}}])
    execute(empty, [preset("fan_speed", "max")], wait=True)
    execute(rooms, [preset("fan_speed", "medium"), preset("water_usage", "low")], wait=True)
    execute(full, [])
    observe("DELETE")
    observe("PUT", "/action", {"action": "execute_now"})
    observe("GET")
    return trace


def timer_diagnostics(port):
    # Compare logger levels and timer-specific messages, excluding timestamps
    # and runtime-specific exception stacks. Preserve emission order.
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=4)
    try:
        connection.request("GET", "/api/v2/valetudo/log/content")
        response = connection.getresponse()
        assert response.status == 200
        log = response.read().decode()
    finally:
        connection.close()
    return re.findall(
        r"\[(WARN|ERROR)\] (Error while (?:manually )?executing timer [\w-]+"
        r"(?: Couldn't find timer (?:action|pre_action) for type: [\w-]+)?)", log)


def compare_imported(folder, cfg):
    # The configuration schema permits older and unknown timer definitions.
    # Express accepts an execute request even when the scheduler skips a type.
    base = {"enabled": False, "dow": [0], "hour": 0, "minute": 0}
    full = {"type": "full_cleanup"}
    first = preset("fan_speed", "high")
    timers = {
        "future": {"action": {"type": "future_cleanup"}, "pre_actions": [first]},
        "future-preset": {"action": full, "pre_actions": [first, {"type": "future_preset"}]},
        "missing-action": {},
        "missing-params": {"action": full, "pre_actions": [first, {"type": "fan_speed_control"}]},
        "null-preset": {"action": full, "pre_actions": [first, None]},
        "missing-rooms": {"action": {"type": "segment_cleanup"}},
        "empty-action": {"action": {}},
        "valid": {"action": full},
    }
    for key, timer in timers.items():
        timer.update(base, id=key)
    (Path(folder) / "timers.json").write_text(json.dumps(timers))
    file = Path(folder) / "imported.json"
    file.write_text(json.dumps(dict(cfg, timers=timers)))
    differences = []
    with original(folder, "--timer-fixture") as js, simulator(file) as rust:
        for key in timers:
            def execute_imported(port):
                response = request(port, "PUT", TIMERS + "/" + key + "/action",
                                   '{"action":"execute_now"}')
                attrs = request(port, "GET", ATTRIBUTES)[2]
                return response, [a for a in attrs if a["__class"] in (
                    "StatusStateAttribute", "PresetSelectionStateAttribute"
                )]

            expected = execute_imported(js)
            actual = execute_imported(rust)
            if expected != actual:
                differences.append((key, expected, actual))
        reference = timer_diagnostics(js)
        observed = timer_diagnostics(rust)
        assert len(reference) == 7, reference
        assert observed == reference, (observed, reference)
        print(f"Passed {len(reference)} timer warning and failure log comparisons")
    assert not differences, differences
    print(f"Passed {len(timers)} imported timer execution and side-effect comparisons")


def run():
    with tempfile.TemporaryDirectory(dir=ROOT / "rust/app/target") as folder:
        file = Path(folder) / "timer.json"
        cfg = json.loads((ROOT / "backend/lib/res/default_config.json").read_text())
        cfg["embedded"] = False
        cfg["robot"]["implementation"] = "MockValetudoRobot"
        for service in ("ntpClient", "networkAdvertisement", "updater", "mqtt"):
            cfg[service]["enabled"] = False
        compare_imported(folder, cfg)
        file.write_text(json.dumps(cfg))
        with original(folder) as js:
            expected = exercise(js)
        with simulator(file) as rust:
            actual = exercise(rust)
        assert len(actual) == len(expected)
        for index, (left, right) in enumerate(zip(expected, actual)):
            assert left == right, (index, left, right)
        print(f"Passed {len(actual)} timer HTTP and robot state comparisons")


if __name__ == "__main__":
    run()
