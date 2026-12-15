"""Run identical ordered requests through the offline firmware-facing routers."""

import json
import os
import subprocess
import tempfile
import time
from pathlib import Path
from uuid import UUID

from parity import candidate, read
from parity_inventory import CHECKS, ROOT, digest, discover

TARGET = ROOT / "rust/app/target"
SERVICES = ("MSmartDummycloud", "MideaValetudoRobot", "MiioValetudoRobot", "fds")


def cases(inventory):
    for key in sorted(inventory):
        if not key.startswith("endpoint/"):
            continue
        service, _, route = key.removeprefix("endpoint/").partition("/")
        if service not in SERVICES:
            continue
        method, path = route.split(" ", 1)
        if method == "ALL":
            method, path = "PATCH", "/unsupported"
        path = path.replace(":part", "room").replace("{/:filename}", "/map.bin?index=1")
        body = (
            None
            if method == "GET"
            else {
                "uuid": "fixture",
                "mapPart": "semantic_node_config",
                "data": [2, 3],
                "type": 4,
                "value": 5,
            }
        )
        host = "api.ipify.org" if path == "/" else "fixture.invalid"
        row = {
            "key": key,
            "service": service,
            "method": method,
            "path": path,
            "host": host,
            "body": body,
        }
        yield row
        if service == "fds":
            yield dict(row, path=path.split("/map.bin")[0])
        if path == "/gslb":
            yield dict(row, path=path + "?timestamp=1234&dm=ot.io.mi.com")
            yield dict(row, path=path + "?dm=ott.io.mi.com")
        if path.endswith("/ota/version/check"):
            for module in (False, 0, "1", True):
                yield dict(row, body={"isModule": module})
        if path == "/acl/device/register":
            yield dict(row, body={})
        if path.endswith("/map/part/get"):
            yield dict(row, body={"mapPart": "unknown"})
        if path.endswith("/map/part/upload"):
            yield dict(row, body={})
            yield dict(row, body={"mapPart": 3, "data": False})
        if path.endswith("/room"):
            yield dict(row, path=path.replace("room", "front%20room"))
            yield dict(row, path=path + "/")
            yield dict(row, path=path.replace("room", "kitchen%2Fwest"))
            yield dict(row, path=path + "/extra")
            for invalid in ("%", "%XZ", "%FF"):
                yield dict(row, path=path.replace("room", invalid))
        if path == "/acl/device/register":
            yield dict(row, body={"uuid": None})
        if path.endswith("/health/ping"):
            yield dict(row, path=path + "/")


def normalize(row, result, start, end):
    data = result["data"]
    if row["path"] in (
        "/sts/files/device-diagnoses",
        "/v1/biz/file/device/uploadFileUrl",
    ):
        url, stamp = data["data"]["url"].rsplit("=", 1)
        assert url == "https://" + row["host"] + "/_valetudo/fileUpload?ts"
        assert start <= int(stamp) <= end
        data["data"]["url"] = url + "=<fixture time>"
        if row["path"].startswith("/sts/"):
            assert UUID(data["nonce"]).version == 4
            data["nonce"] = "<uuid>"
    return result


def run(stage, rows):
    (stage / "cloud.json").write_text(json.dumps(rows, separators=(",", ":")))
    start = time.time_ns() // 1000000
    subprocess.run(
        ["node", CHECKS / "cloud-routes.cjs"],
        cwd=stage,
        timeout=30,
        check=True,
        env=dict(os.environ, NODE_ENV="production"),
    )
    subprocess.run(
        [
            "cargo",
            "test",
            "--locked",
            "--manifest-path",
            "rust/drivers/Cargo.toml",
            "--lib",
            "cloud_route_replay",
        ],
        env=dict(
            os.environ,
            CARGO_TARGET_DIR=str(TARGET / "tests"),
            VALETUDO_CLOUD_REPLAY=str(stage),
        ),
        cwd=ROOT,
        check=True,
        timeout=240,
    )
    end = time.time_ns() // 1000000
    batches = {}
    for side in ("original", "rust"):
        batch = sorted(read(stage / f"cloud-{side}.json"), key=lambda r: r["index"])
        assert [r["index"] for r in batch] == list(range(len(rows)))
        batches[side] = [normalize(row, r, start, end) for row, r in zip(rows, batch)]
    return batches


def main():
    original = Path(os.environ["VALETUDO_ORIGINAL"])
    identity = candidate()
    inventory = discover(original)
    rows = [dict(row, index=i) for i, row in enumerate(cases(inventory))]
    assert {row["service"] for row in rows} == set(SERVICES)
    with tempfile.TemporaryDirectory(dir=TARGET) as tmp:
        batches = run(Path(tmp), rows)
    results = {}
    errors = []
    for row in rows:
        key = row["key"]
        i = row["index"]
        case = results.setdefault(
            key,
            {
                "reference": inventory[key]["reference"],
                "command": "python3 -B rust/checks/cloud_routes.py",
                "fixture": "synthetic cloud responses and ordered upload callbacks",
                "status": "completed",
                "original": [],
                "rust": [],
            },
        )
        for side in batches:
            case[side].append(digest([row, batches[side][i]]))
        if case["original"][-1] != case["rust"][-1]:
            errors.append([key, i])
            print(
                i,
                row["path"],
                [(s, b[i]["status"], b[i]["events"]) for s, b in batches.items()],
            )
    assert candidate() == identity and discover(original) == inventory
    (TARGET / "cloud.json").write_text(
        json.dumps({"candidate": identity, "results": results, "differences": errors})
        + "\n"
    )
    print(len(rows), "requests,", len(results), "routes,", len(errors), "differences")
    return int(bool(errors))


if __name__ == "__main__":
    raise SystemExit(main())
