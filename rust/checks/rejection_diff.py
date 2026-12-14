"""Record fresh JS failures twice, then replay them with the Rust executable."""
import json
import os
import re
from pathlib import Path
import subprocess
import tempfile

from smoke import BINARY, ROOT


def requests():
    for name, body in [
        ("ManualControlCapability", {"action": "move", "movementCommand": "forward"}),
        ("ConsumableMonitoringCapability/unknown", {"action": "reset"}),
        ("ConsumableMonitoringCapability/brush/unknown", {"action": "reset"}),
        ("KeyLockCapability", {"action": "toggle"}),
        ("GoToLocationCapability", {"action": "goto", "coordinates": None}),
        ("GoToLocationCapability", {"action": "goto", "coordinates": {"x": 1, "y": "5"}}),
        ("ZoneCleaningCapability", {"action": "clean", "zones": [None]}),
        ("ZoneCleaningCapability", {"action": "clean", "zones": [{}]}),
        ("ZoneCleaningCapability", {"action": "clean", "zones": [{"points": {"pA": None}}]}),
        ("MapSegmentationCapability", {"action": "start_segment_action", "segment_ids": "1"}),
        ("MappingPassCapability", {"action": "cancel"}),
        ("SpeakerVolumeControlCapability", {"action": "set_volume", "value": "30"}),
        ("PendingMapChangeHandlingCapability", {"action": "ignore"}),
        ("DoNotDisturbCapability", {"start": None, "end": {}}),
        ("BasicControlCapability", {"action": ["start"]}),
        ("BasicControlCapability", {"action": ["start", "pause"]}),
        ("BasicControlCapability", {"action": [["stop"]]}),
        ("KeyLockCapability", {"action": ["enable"]}),
        ("MappingPassCapability", {"action": ["start_mapping"]}),
    ]:
        yield "PUT", "robot/capabilities/" + name, body
    for cap in ("FanSpeed", "WaterUsage", "OperationMode"):
        for name in ("unavailable", "", 42, None):
            yield "PUT", f"robot/capabilities/{cap}ControlCapability/preset", {"name": name}

    for patch in [
        {"dow": False}, {"minute": "4"}, {"hour": None}, {"action": {}},
        {"action": {"type": "segment_cleanup"}}, {"action": {"type": "invalid"}},
        {"pre_actions": [None]}, {"pre_actions": [{"type": "operation_mode_control"}]},
    ]:
        yield "POST", "timers", dict({
            "dow": [1], "hour": 0, "minute": 10, "enabled": False,
            "action": {"type": "full_cleanup"},
        }, **patch)
    yield "PUT", "timers/unknown/action", {"action": "execute_now"}
    yield "DELETE", "timers/unknown", None
    yield "GET", "timers", None
    yield "PUT", "events/unknown/interact", {"interaction": "ok"}
    yield "PUT", "valetudo/log/level", {"level": "not-a-level"}
    yield "PUT", "valetudo/action", {"action": "unknown"}
    yield "PUT", "updater", {"action": "unknown"}


def run():
    with tempfile.TemporaryDirectory(dir=ROOT / "rust/app/target") as tmp:
        work = Path(tmp)
        cases = []
        for i, (method, route, body) in enumerate(requests()):
            case = {
                "name": f"{i:03d}-" + route.lower().replace("/", "-"),
                "method": method, "path": "/api/v2/" + route,
            }
            if body is not None:
                case.update(headers={"Content-Type": "application/json"}, body=json.dumps(body))
            cases.append(case)
        inputs = work / "requests.jsonl"
        inputs.write_text("".join(json.dumps(case) + "\n" for case in cases))
        env = {**os.environ, "TMPDIR": tmp, "VALETUDO_ASSETS": str(ROOT / "frontend/build")}
        for key in ("VALETUDO_CONFIG_PATH", "VALETUDO_SERVICE_FIXTURE", "VALETUDO_LOG_PATH",
                    "VALETUDO_PHOENIX_CYCLE_DATA", "PORT"):
            env.pop(key, None)
        subprocess.run([
            "rust-anything", "app", "record", tmp, "--http", "--no-traps",
            "--normalize", "key-order", "--inputs", str(inputs), "--ready", "GET /api/v2/robot",
            "--", "node", str(ROOT / "rust/checks/original.cjs"),
        ], check=True, env=env, timeout=90)
        manifest = json.loads((work / "rust/app-cases/rust-anything.json").read_text())
        assert manifest["recorded"] == [case["name"] for case in cases], manifest["recorded"]
        statuses = []
        for name in manifest["recorded"]:
            response = (work / "rust/app-cases/http" / (name + ".toml")).read_text()
            statuses.append(int(re.search(r"^status = (\d+)$", response, re.M)[1]))
        assert {200, 400, 404, 500}.issubset(statuses), statuses
        print(f"Original returned {sum(s >= 400 for s in statuses)} errors in {len(statuses)} cases")
        subprocess.run([
            "rust-anything", "app", "replay", tmp, "--build", str(BINARY),
        ], check=True, env=env, timeout=90)


if __name__ == "__main__":
    run()
