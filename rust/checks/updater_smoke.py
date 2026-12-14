"""Exercise the executable and a synthetic release mirror in a private directory."""
import hashlib
from http.client import RemoteDisconnected
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import tempfile
from threading import Thread
import time
from unittest.mock import patch

from smoke import call, simulator

BINARY = b"only synthetic data\n" * 2048
NAME = "valetudo-armv7.upx"
UPDATE = "/api/v2/updater"
RESOURCES = {
    "/repos/Hypfer/Valetudo/releases": [{
        "draft": False, "prerelease": False, "tag_name": "fixture",
        "published_at": "2026-12-01T00:00:00Z", "body": "local test",
        "url": "https://api.github.com/release",
    }],
    "/release": {"assets": [
        {"name": "valetudo_release_manifest.json",
         "browser_download_url": "https://github.com/manifest"},
        {"name": NAME, "browser_download_url": "https://github.com/binary"},
    ]},
    "/manifest": {"version": "fixture", "sha256sums": {
        NAME: hashlib.sha256(BINARY).hexdigest(),
    }},
    "/binary": BINARY,
}


class Mirror(BaseHTTPRequestHandler):
    def do_GET(self):
        value = RESOURCES.get(self.path)
        if value is None:
            self.send_error(404)
            return
        data = value if isinstance(value, bytes) else json.dumps(value).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def wait_for(port, phase):
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline:
        try:
            state = json.loads(call(port, UPDATE + "/state"))
            assert state["__class"] != "ValetudoUpdaterErrorState", state
            if state["__class"] == f"ValetudoUpdater{phase}State" and not state["busy"]:
                return state
        except (ConnectionError, RemoteDisconnected):
            if phase != "Idle":
                raise
        time.sleep(0.02)
    raise TimeoutError(phase)


def run(folder, peer, phoenix):
    settings = folder / "config.json"
    settings.write_text(json.dumps({
        "embedded": True, "robot": {"implementation": "MockValetudoRobot"},
        "networkAdvertisement": {"enabled": False},
        "ntpClient": {"enabled": False, "server": "127.0.0.1", "port": 123,
                      "interval": 28800000, "timeout": 10000},
    }))
    log = folder / "service.log"
    options = {
        "updatePeer": f"127.0.0.1:{peer}", "phoenix": phoenix,
        "temporary": 0, "shared": 25 << 20, "capacity": 80 << 20,
        "totalMemory": 512 << 20, "rss": 32 << 20,
    }
    cycle = {"generation": 1, "history": [
        {"reason": "memory_usage", "timestamp": 100, "metaData": {"description": "fixture"}}
    ]}
    with patch.dict(os.environ, TMPDIR=str(folder), VALETUDO_LOG_PATH=str(log),
                    VALETUDO_SERVICE_FIXTURE=json.dumps(options),
                    VALETUDO_PHOENIX_CYCLE_DATA=json.dumps(cycle)), simulator(settings) as port:
        runtime = "/api/v2/system/runtime/info"
        before = json.loads(call(port, runtime))
        assert before["phoenix"]["generation"] == (2 if phoenix else 0)
        original_map = json.loads(call(port, "/api/v2/robot/state/map"))["metaData"]["nonce"]
        call(port, UPDATE, body={"action": "check"})
        pending = wait_for(port, "ApprovalPending")
        call(port, UPDATE, body={"action": "download"})
        staged = wait_for(port, "ApplyPending")
        assert staged["downloadPath"] == pending["downloadPath"]
        path = Path(staged["downloadPath"]).resolve(strict=True)
        root = path.parent.parent
        assert root.parent == folder.resolve() and root.name.startswith("valetudo-")
        assert path.parent.name == "shm" and path.read_bytes() == BINARY
        path.unlink()  # Only the open descriptor remains.
        call(port, UPDATE, body={"action": "apply"})
        wait_for(port, "Idle")
        destination = root / "valetudo"
        assert destination.read_bytes() == BINARY
        assert destination.stat().st_mode & 0o111 == 0
        after = json.loads(call(port, runtime))
        assert after["pid"] == before["pid"]
        assert after["phoenix"]["generation"] == (3 if phoenix else 0)
        nonce = json.loads(call(port, "/api/v2/robot/state/map"))["metaData"]["nonce"]
        assert (nonce == original_map) == phoenix
        events = json.loads(call(port, "/api/v2/events"))
        if phoenix:
            assert events[0]["newVersion"] == "fixture" and events[0]["generation"] == 3
            assert events[1]["description"] == "fixture"
        else:
            assert all(e["__class"] != "ValetudoUpdatedValetudoEvent" for e in events)
        assert log.read_bytes() == call(port, "/api/v2/valetudo/log/content")
    assert not root.exists()
    assert log.read_text().count("Valetudo shutdown done") == 2


if __name__ == "__main__":
    with HTTPServer(("127.0.0.1", 0), Mirror) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            for enabled in (True, False):
                with tempfile.TemporaryDirectory() as temp:
                    run(Path(temp), server.server_port, enabled)
        finally:
            server.shutdown()
            thread.join()
    print("Passed staged descriptor, inert apply, Phoenix and cold restart, logs and cleanup")
