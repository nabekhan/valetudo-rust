"""Compare two disposable loopback servers, including middleware and rejected writes."""

import base64
import gzip
import http.client
import json
import os
import re
import socket
import subprocess
import tempfile
import time
import zlib
from contextlib import contextmanager
from pathlib import Path
from unittest.mock import patch

from smoke import AUTH, CREDS, ROOT, simulator


@contextmanager
def original(folder, *args):
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    with subprocess.Popen(
        ["node", "rust/checks/original.cjs", *args],
        cwd=ROOT,
        env={**os.environ, "PORT": str(port), "TMPDIR": str(folder)},
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    ) as proc:
        try:
            for _ in range(200):
                assert proc.poll() is None, "original exited during startup"
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=1):
                        break
                except OSError:
                    time.sleep(0.05)
            else:
                raise TimeoutError("original startup")
            yield port
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=6)


def request(port, method, path, body=None, headers=None):
    con = http.client.HTTPConnection("127.0.0.1", port, timeout=8)
    try:
        con.request(method, path, body, {"Content-Type": "application/json", **(headers or {})})
        res = con.getresponse()
        data = res.read()
        if res.getheader("X-RateLimit-Limit"):
            assert int(res.getheader("X-RateLimit-Reset")) > 0
            if res.status == 429:
                assert 0 < int(res.getheader("Retry-After")) <= 60
        keys = (
            "Content-Type",
            "WWW-Authenticate",
            "Allow",
            "Server",
            "X-Castrop",
            "Content-Security-Policy",
            "X-RateLimit-Limit",
            "X-RateLimit-Remaining",
            "Content-Encoding",
            "Location",
            "Cache-Control",
            "Accept-Ranges",
            "X-Content-Type-Options",
        )
        if path in ("/", "/index.html", "/robots.txt", "/manifest.json", "/api/v2/robot"):
            keys += ("ETag", "Content-Range", "Vary", "Last-Modified")
        meta = {k: res.getheader(k) for k in keys if res.getheader(k)}
        if meta.get("Content-Encoding") == "gzip":
            data = gzip.decompress(data)
        if meta.get("Content-Encoding") == "deflate":
            data = zlib.decompress(data)
        if data and res.status != 206 and "application/json" in meta.get("Content-Type", ""):
            data = json.loads(data)
        if path.endswith("/log/content") and res.status == 200:
            assert data
            data = None  # logger text and timestamps are specific to each process
        if res.status == 404 and method == "GET" and "text/html" in meta.get("Content-Type", ""):
            assert data in [
                f.read_bytes() for f in (ROOT / "backend/lib/webserver/res/404").glob("*.html")
            ]
            data = None
        return res.status, meta, data
    finally:
        con.close()


def route_cases():
    """Discover every original registered simulator router directly from the JS sources."""
    base = ROOT / "backend/lib/webserver"
    mapping = dict(
        re.findall(
            r"\[capabilities\.(\w+)\.TYPE\]: capabilityRouters\.(\w+)",
            (base / "CapabilitiesRouter.js").read_text(),
        )
    )
    profiles = json.loads((ROOT / "rust/robot/src/profiles.json").read_text())
    mock = next(m for m in profiles["models"] if m["implementation"] == "MockValetudoRobot")
    mounted = dict(
        re.findall(r'"/api/v2/([a-z]+)/", new (\w+Router)', (base / "WebServer.js").read_text())
    )
    mounted.update(
        robot="RobotRouter",
        valetudo="ValetudoRouter",
        **{"robot/capabilities": "CapabilitiesRouter"},
    )
    paths = {name: base / (router + ".js") for name, router in mounted.items()}
    for index in mock["standalone"]:
        cap = profiles["catalog"][index]["name"]
        prefix = "robot/capabilities/" + cap
        paths[prefix] = base / "capabilityRouters" / (mapping[cap] + ".js")
        yield "OPTIONS", "/api/v2/" + prefix + "/properties"
    for mount, file in paths.items():
        for verb, suffix in re.findall(
            r'this.router\.(get|post|put|delete)\(\s*"([^"]+)"', file.read_text()
        ):
            suffix = suffix.replace(":type{/:sub_type}", "brush/main").replace(":id", "missing")
            path = "/api/v2/" + mount + suffix
            yield "OPTIONS", path
            if verb in ("put", "post"):
                yield verb.upper(), path, b"[]"
                yield verb.upper(), path, b'{"action":"unknown"}'


def cases(js):
    api = "/api/v2"
    action = api + "/valetudo/action"
    basic = api + "/robot/capabilities/BasicControlCapability"
    for path in ("/", "/index.html", "/manifest.json", "/robots.txt"):
        yield "GET", path
        yield "GET", path, None, {"Range": "bytes=0-2"}
        yield "GET", path, None, {"Range": "bytes=99999999-"}
    # Use the original server's actual validators on both sides. A stale
    # validator suppresses even a range past EOF.
    for offsets in ("0-1,2-3", "3-6,0-4", "-3", "0-1,4-5", "99999999-,2-3",
                    "99999998-,99999999-", "5-2", "4-99999999", "-99999999"):
        yield "GET", "/robots.txt", None, {"Range": "bytes=" + offsets}
    _, validators, _ = request(js, "GET", "/robots.txt")
    modified, tag = validators["Last-Modified"], validators["ETag"]
    old = "Mon, 01 Jan 1990 00:00:00 GMT"
    for condition in (
        {"If-Modified-Since": modified},
        {"If-Modified-Since": modified, "Cache-Control": "no-cache"},
        {"If-None-Match": '"old"', "If-Modified-Since": modified},
        {"If-None-Match": tag, "Range": "bytes=0-2"},
        {"If-None-Match": tag, "Range": "bytes=99999999-"},
        {"If-Match": '"old"'},
        {"If-Unmodified-Since": old},
        {"If-Match": tag, "If-Unmodified-Since": old},
        {"If-None-Match": tag},
        {"If-None-Match": '"old", ' + tag.removeprefix("W/")},
    ):
        yield "GET", "/robots.txt", None, condition
    for validator in (
        tag, modified, '"old"', old, "invalid",
    ):
        for offsets in ("bytes=0-2", "bytes=99999999-"):
            yield "GET", "/robots.txt", None, {"Range": offsets, "If-Range": validator}
    yield "GET", "/static?x=1"
    yield "GET", api + "/robot", None, {"If-None-Match": "*"}
    yield "GET", api + "/robot", None, {"If-None-Match": "*", "Cache-Control": "no-cache"}
    for encoding in ("gzip", "deflate"):
        yield "GET", api + "/robot/state/attributes", None, {"Accept-Encoding": encoding}
    yield from route_cases()
    mqtt_path = api + "/valetudo/config/interfaces/mqtt"
    mqtt = json.loads((ROOT / "backend/lib/res/default_config.json").read_text())["mqtt"]
    mqtt["connection"]["host"] = "127.0.0.1"
    # Fallback validation accepts arbitrary JSON leaves. Private fields
    # still use the router's truthiness test, including arrays and objects.
    malformed = json.loads(json.dumps(mqtt))
    private = malformed["connection"]["authentication"]
    private["credentials"].update(username=42, password={"value": "synthetic"})
    private["clientCertificate"].update(certificate=[], key=["synthetic"])
    yield "PUT", mqtt_path, json.dumps(malformed)
    yield "GET", mqtt_path
    for group in private.values():
        for key in group.keys() - {"enabled"}:
            group[key] = "<redacted>"
    yield "PUT", mqtt_path, json.dumps(malformed)
    yield "GET", mqtt_path
    # A redaction marker must not invent a missing saved credential.
    missing = private["credentials"]
    del missing["password"]
    yield "PUT", mqtt_path, json.dumps(malformed)
    missing["password"] = "<redacted>"
    yield "PUT", mqtt_path, json.dumps(malformed)
    yield "GET", mqtt_path
    mqtt["connection"]["authentication"]["credentials"]["password"] = "fixture"
    mqtt["optionalExposedCapabilities"] = ["KeyLockCapability", "KeyLockCapability"]
    mqtt["connection"]["extra"] = "ignore"
    yield "PUT", mqtt_path, json.dumps(mqtt)
    yield "GET", mqtt_path
    mqtt["connection"]["authentication"]["credentials"]["password"] = "<redacted>"
    yield "PUT", mqtt_path, json.dumps(mqtt)
    yield "GET", mqtt_path
    yield "GET", api + "/ntpclient/config"
    # Restore the complete DTO before testing a restart with schema-checked settings.
    ntp = {
        "enabled": False,
        "server": "127.0.0.1",
        "port": 123,
        "interval": 28800000,
        "timeout": 10000,
    }
    yield "PUT", api + "/ntpclient/config", json.dumps(dict(ntp, unknown=True))
    yield "GET", api + "/ntpclient/config"
    for name in ("Bedroom!", "Synthetic"):
        yield "PUT", api + "/valetudo/config/customizations", json.dumps({"friendlyName": name})
        yield "GET", api + "/valetudo/config/customizations"
    for cap, obj in (
        ("WifiConfigurationCapability", {"ssid": "x", "credentials": None}),
        ("GoToLocationCapability", {"action": "goto", "coordinates": None}),
        ("GoToLocationCapability", {"action": "goto", "coordinates": {}}),
        ("ZoneCleaningCapability", {"action": "clean", "zones": [None]}),
        ("ZoneCleaningCapability", {"action": "clean", "zones": [{"points": {}}]}),
        ("FanSpeedControlCapability/preset", {"name": 42}),
        ("DoNotDisturbCapability", {"start": True, "end": True}),
        ("MapSegmentationCapability", {"action": "start_segment_action", "segment_ids": [None]}),
    ):
        yield "PUT", api + "/robot/capabilities/" + cap, json.dumps(obj)
    for path in ("/timers/%6dissing", "/events/%ZZ", "/timers/%2F", "/events/%FE"):
        yield "GET", api + path
    for body in (
        {"action": {"type": "segment_cleanup"}},
        {"action": {"type": "full_cleanup"}},
        {"action": {"type": "full_cleanup"}, "pre_actions": [{"type": "fan_speed_control"}]},
    ):
        yield (
            "POST",
            api + "/timers",
            json.dumps(dict(body, dow=[1], hour=1, minute=2, enabled=False)),
        )
    yield "GET", "/API/V2/ROBOT/?test"
    yield "GET", api + "/robot/Capabilities/fanSpeedControlCapability/PRESETS"
    yield "HEAD", api + "/robot"
    yield "GET", api + "/events/missing"
    yield "GET", api + "/robot/state/map//"
    for path in (api + "/robot", basic, api + "/timers", api + "/timers/missing", "/unknown"):
        yield "OPTIONS", path
    for path in (api + "/robot", api + "/unknown", "/missing", basic + "/missing"):
        yield "PUT", path, b"{}"
    for body in (b"", b"{}", b"[]", b"[1]", b"null", b"5", b'"x"', b"{", b" " * 102401):
        yield "PUT", action, body
    for method, path in (
        ("GET", api + "/robot"),
        ("POST", "/missing"),
        ("DELETE", api + "/timers/missing"),
    ):
        yield method, path, b"{"
    payload = b'{"action":"dismissWelcomeDialog"}'
    for encoding, data in (
        ("gzip", gzip.compress(payload)),
        ("deflate", zlib.compress(payload)),
        ("unknown", payload),
        ("gzip", b"bad"),
    ):
        yield "PUT", action, data, {"Content-Encoding": encoding}
    compressed = subprocess.check_output(
        [
            "node",
            "-e",
            "process.stdout.write(require('node:zlib').brotliCompressSync(require('node:fs').readFileSync(0)))",
        ],
        input=payload,
        timeout=5,
    )
    yield "PUT", action, compressed, {"Content-Encoding": "br"}
    yield "PUT", action, gzip.compress(b" " * 102401), {"Content-Encoding": "gzip"}
    for charset in ("utf-16le", "utf-16be"):
        yield (
            "PUT",
            action,
            payload.decode().encode(charset),
            {"Content-Type": "application/json; charset=" + charset},
        )
    for mime in (
        "text/plain",
        "application/json; charset=ascii",
        "application/json; charset=utf-8",
    ):
        yield "PUT", action, payload, {"Content-Type": mime}
    yield "PUT", action, b"\xef\xbb\xbf" + payload
    yield "PUT", basic, b'{"action":"bad"}'
    yield "PUT", api + "/updater", b'{"action":"bad"}'
    yield "PUT", api + "/valetudo/log/level", b'{"level":"invalid"}'
    yield "PUT", api + "/valetudo/config/interfaces/mqtt", b'{"enabled":false}'
    for path in ("/networkadvertisement/config", "/valetudo/config/duststreaming"):
        yield "PUT", api + path, b'{"enabled":"false"}'
        yield "PUT", api + path, b'{"enabled":false,"extra":1}'
        yield "GET", api + path
    yield "GET", api + "/valetudo/log/content", None, {"Range": "bytes=0-2"}
    yield "GET", api + "/valetudo/log/content", None, {"Range": "bytes=99999999-"}
    yield "GET", api + "/valetudo/log/content", None, {
        "Range": "bytes=99999999-", "If-Range": '"old"'
    }
    for _ in range(31):
        yield "GET", api + "/valetudo/log/content"
    yield "PUT", AUTH, b'{"enabled":true,"username":"operator","password":"only-a-test","extra":1}'
    for auth in ("Bearer x", "Basic Zm9v", "Basic YTpi", "Basic Y3lwaGVycHVua3M6Y3lwaGVycHVua3M="):
        yield "GET", api + "/robot", None, {"Authorization": auth}
    yield "GET", "/", None, {"Authorization": "Basic Y3lwaGVycHVua3M6Y3lwaGVycHVua3M="}
    yield "PUT", AUTH, b"{"
    yield "GET", AUTH, None, CREDS
    yield "GET", "/_killswitch/camera"
    for raw in ("operator:wrong\nline", "operator:line\u2028break", "other:xyz", "operator:only-a-test"):
        encoded = base64.b64encode(raw.encode()).decode().rstrip("=")
        yield "GET", AUTH, None, {"Authorization": "bAsIc   " + encoded}
    rotated = {"Authorization": "Basic " + base64.b64encode(b"local:rotate:pass").decode()}
    yield "PUT", AUTH, b'{"enabled":true,"username":"local","password":"rotate:pass"}', CREDS
    yield "GET", AUTH, None, CREDS
    yield "GET", AUTH, None, rotated
    yield "PUT", AUTH, b'{"enabled":false,"username":"local","password":""}', rotated
    yield "GET", AUTH
    yield "PUT", AUTH, b'{"enabled":true,"username":"operator","password":""}'
    yield "PUT", AUTH, b'{"enabled":true,"username":"operator","password":"only-a-test"}'
    yield "GET", AUTH, None, CREDS


def compressed_event(port, encoding, target):
    """Read one message without closing the response or waiting for a second event."""
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=7)
    try:
        conn.request("GET", "/api/v2/robot/state/map/sse", headers={"Accept-Encoding": encoding})
        res = conn.getresponse()
        assert res.status == 200 and res.getheader("Content-Encoding") == encoding
        headers = [
            res.getheader(key)
            for key in ("Cache-Control", "Content-Type", "Vary", "X-Accel-Buffering")
        ]
        command = "/api/v2/robot/capabilities/GoToLocationCapability"
        assert (
            request(
                port,
                "PUT",
                command,
                json.dumps({"action": "goto", "coordinates": {"x": target, "y": 1200}}),
            )[0]
            == 200
        )
        decoder = zlib.decompressobj(31 if encoding == "gzip" else 15)
        data = b""
        cutoff = time.monotonic() + 6
        while b"\n\n" not in data:
            block = res.read1(8192)
            assert block and len(data) < 8_000_000 and time.monotonic() < cutoff, (
                port,
                encoding,
                len(data),
            )
            data += decoder.decompress(block)
        event, payload = data.split(b"\n\n", 1)[0].splitlines()
        assert event == b"event: MapUpdated" and payload.startswith(b"data: ")
        state = json.loads(payload[6:])
        predicted = [e for e in state["entities"] if e["type"] == "predicted_path"]
        assert predicted and predicted[-1]["points"][-2:] == [target, 1200]
        return headers, state["size"], predicted
    finally:
        conn.close()


def timer_lifecycle(port):
    path = "/api/v2/timers"
    body = {
        "hour": 9,
        "minute": 25,
        "dow": [4, 0, 1],
        "action": {"type": "full_cleanup"},
        "label": "012345678901234567890123456789",
        "extra": "ignore",
        "pre_actions": [
            {"type": "ignored"},
            {"type": "fan_speed_control", "params": {"value": "low", "x": 1}},
        ],
    }
    assert request(port, "POST", path, json.dumps(body))[0] == 200
    timers = request(port, "GET", path)[2]
    assert len(timers) == 1
    key = next(iter(timers))
    url = path + "/" + key
    before = request(port, "GET", url)[2]
    assert before.pop("id") == key
    body["action"] = {
        "type": "segment_cleanup",
        "params": {"segment_ids": ["2", "1"], "iterations": 2},
    }
    assert request(port, "PUT", url, json.dumps(body))[0] == 200
    after = request(port, "GET", url)[2]
    assert after.pop("id") == key
    assert request(port, "DELETE", url)[0] == 200
    assert request(port, "GET", url)[0] == 404
    return before, after


def media_cases():
    prefix = "/api/v2/robot/capabilities/"
    stream = prefix + "DuststreamingCapability/stream"
    image = prefix + "ObstacleImagesCapability/img/Ab%2fCD"
    for name in ("DuststreamingCapability", "ObstacleImagesCapability"):
        yield "GET", prefix + name + "/properties"
    yield "GET", stream
    yield "PUT", "/api/v2/valetudo/config/duststreaming", b'{"enabled":true}'
    yield "GET", stream
    for _ in range(4):
        yield "GET", image
    yield "PUT", AUTH, b'{"enabled":true,"username":"operator","password":"only-a-test"}'
    yield "GET", stream
    yield "GET", image
    for _ in range(6):
        yield "GET", "/_killswitch/camera"


def compare_media(tmp, observe=None):
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as peer:
        peer.bind(("127.0.0.1", 0))
        cfg = {
            "embedded": False,
            "robot": {
                "implementation": "DreameD10SPlusValetudoRobot",
                "implementationSpecificConfig": {
                    "localPort": peer.getsockname()[1],
                    "cloudPort": 0,
                    "uploadPort": 0,
                    "deviceId": 9,
                    "localSecret": "29" * 16,
                    "cloudSecret": "2a" * 16,
                },
            },
        }
        file = Path(tmp) / "media.json"
        file.write_text(json.dumps(cfg))
        with original(tmp, "--media") as js, simulator(file) as rust:
            for count, case in enumerate(media_cases(), 1):
                expected = request(js, *case)
                got = request(rust, *case)
                assert expected == got, (case[:2], expected, got)
                if observe:
                    observe(case, expected, got)
        print(f"Passed {count} media and global rate limit comparisons")


# Both servers must read the same original files to compare bodies, ETags and mtimes.
@patch.dict(os.environ, VALETUDO_ASSETS=str(ROOT / "frontend/build"))
def run():
    with tempfile.TemporaryDirectory(dir=ROOT / "rust/app/target") as tmp:
        compare_media(tmp)
        cfg = json.loads((ROOT / "backend/lib/res/default_config.json").read_text())
        cfg["embedded"] = False
        cfg["robot"]["implementation"] = "MockValetudoRobot"
        for key in ("ntpClient", "networkAdvertisement", "updater", "mqtt"):
            cfg[key]["enabled"] = False
        file = Path(tmp) / "config.json"
        file.write_text(json.dumps(cfg))
        failed = 0
        with original(tmp) as js, simulator(file) as rust:
            assert timer_lifecycle(js) == timer_lifecycle(rust)
            for encoding, target in (("gzip", 1550), ("deflate", 1660)):
                expected = compressed_event(js, encoding, target)
                actual = compressed_event(rust, encoding, target)
                assert expected == actual, (expected, actual)
            for count, case in enumerate(cases(js), 1):
                ref = request(js, *case)
                got = request(rust, *case)
                if case[:2] == ("GET", AUTH):
                    request_expected = ref
                if ref != got:
                    failed += 1
                    print(count, *case[:2], str(ref)[:310], str(got)[:310])
        assert not failed, f"{failed}/{count} HTTP differences"
        stored = json.loads(file.read_text())
        assert (
            stored["mqtt"]["connection"]["authentication"]["credentials"]["password"] == "fixture"
        )
        assert stored["ntpClient"]["server"] == "127.0.0.1"
        assert stored["valetudo"]["customizations"]["friendlyName"] == "Synthetic"
        with simulator(file) as restarted:
            assert request(restarted, "GET", AUTH, None, CREDS) == request_expected
        print(
            f"Passed {count} HTTP comparisons, timer CRUD, gzip/deflate SSE and authenticated restart"
        )


if __name__ == "__main__":
    run()
