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


# Each witness requires an actual paired response. The source pin fixes
# line numbers. Do not credit registration paths for generic 404s.
def route_witnesses():
    cloud = "msmart/MSmartDummycloud"
    robot = "core/ValetudoRobot"
    mock = "robots/mock/MockValetudoRobot"
    router = "webserver/RobotRouter"
    settings = "webserver/ValetudoRouter"
    state = "GET /api/v2/robot/state"
    for suffix, line in [
        ("m7/map/list/:part", 207),
        ("m7/map/list/mop/:part", 218),
        ("m7/map/part/upload", 240),
        ("cruise/list/points", 250),
    ]:
        yield "MSmartDummycloud/POST /v1/dev2pro/" + suffix, {cloud: [line]}
    yield "MSmartDummycloud/POST /logService/v1/dev/event-tracking", {cloud: [380]}
    yield (
        "fds/PUT /api/miio/fds_upload_handler{/:filename}",
        {"robots/MiioValetudoRobot": [107, 119]},
    )
    yield "MiioValetudoRobot/GET /gslb", {"robots/MiioValetudoRobot": [253]}
    yield (
        "MideaValetudoRobot/POST /v1/ota/version/check",
        {"robots/midea/MideaValetudoRobot": [473]},
    )
    for path, name, lines in [
        ("GET /api/v2/robot/capabilities/", "CapabilitiesRouter", [22, 26]),
        ("GET /_killswitch/camera", "KillswitchRouter", [21, 25]),
        ("GET /api/v2/mqtt/properties", "MQTTRouter", [18, 22]),
        ("GET /api/v2/ntpclient/status", "NTPClientRouter", [18, 22]),
        (
            "GET /api/v2/networkadvertisement/properties",
            "NetworkAdvertisementManagerRouter",
            [18, 22],
        ),
        ("GET /_ssdp/valetudo.xml", "SSDPRouter", [22, 26]),
        ("GET /api/v2/system/host/info", "SystemRouter", [15, 19]),
        ("PUT /api/v2/timers/:id/action", "TimerRouter", [27, 31]),
        ("GET /api/v2/updater/state", "UpdaterRouter", [19, 23]),
        ("GET /api/v2/events/", "ValetudoEventRouter", [16, 20]),
    ]:
        yield path, {"webserver/" + name: lines}
    yield (
        "PUT /api/v2/valetudo/config/interfaces/http/auth/basic",
        {"webserver/WebServer": [92]},
    )
    yield state, {router: [22, 27]}
    yield (
        state + "/sse",
        {router: [23, 76, 83], robot: [313, 314, 321, 322, 346], mock: [116, 117]},
    )
    yield (
        state + "/map/sse",
        {
            router: [97],
            robot: [345, 348, 355, 356],
            mock: [130, 131],
            "robots/mock/capabilities/MockGoToLocationCapability": [25],
        },
    )
    yield (
        state + "/attributes/sse",
        {router: [90], robot: [328, 331, 338, 339], mock: [123, 124]},
    )
    yield "GET /api/v2/valetudo/", {settings: [32, 37]}
    yield "GET /api/v2/valetudo/log/content/sse", {settings: [33, 222, 228]}


def link_routes(inventory, results, add):
    sites = {
        v["reference"]: k
        for k, v in inventory.items()
        if k.startswith("lifecycle/backend/")
    }
    for route, files in route_witnesses():
        endpoint = "endpoint/" + route
        if endpoint not in results:
            continue
        case = results[endpoint]
        for path, lines in files.items():
            for line in lines:
                key = sites[f"backend/lib/{path}.js:{line}"]
                add(
                    key,
                    dict(
                        case,
                        command=" && ".join(case["command"]),
                        fixture=endpoint + " via " + ", ".join(case["fixture"]),
                    ),
                )


def collect(source, files):
    identity = candidate()
    inventory = discover(source)
    results = {}

    router_sites = {
        (Path(v["reference"].split(":")[0]).stem, v["fixture"].split(" ")[0]): k
        for k, v in inventory.items()
        if k.startswith("lifecycle/backend/lib/webserver/capabilityRouters/")
    }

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
                    for file, method in request.get("hooks", []):
                        # Only credit an initializer with a paired dispatched
                        # read or write on that same capability instance.
                        if method not in ("preInit", "initRoutes"):
                            raise ValueError("Unexpected router hook")
                        for site in [
                            (file, "method." + method),
                            ("CapabilityRouter", "this." + method),
                        ]:
                            if router_sites[site] not in results:
                                add(router_sites[site], evidence)
                        if method == "initRoutes":
                            for operation in evidence["original"].get("calls", []):
                                site = router_sites.get(
                                    (file, "this.capability." + operation)
                                )
                                if site and site not in results:
                                    add(site, evidence)
                    for base in request.get("bases", []):
                        expected = {
                            "PresetSelectionCapability": "presets",
                            "ValetudoBasedCapability": "properties",
                        }[base]
                        if resource != expected or request["method"] != "GET":
                            raise ValueError("Unexpected base-class route " + key)
                        add("export/" + base, evidence)

    link_routes(inventory, results, add)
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
