"""Run a relocated release with no inherited configuration or executable search path."""

import gzip
import http.client
import json
import os
import re
import select
import shutil
import socket
import subprocess
import tempfile
from contextlib import contextmanager
from pathlib import Path
from unittest.mock import patch

from mqtt_lifecycle import exercise as mqtt_lifecycle
from smoke import AUTH, CREDS, ROOT, call
from smoke import run as smoke

DIST = ROOT / "rust/app/target/dist/valetudo"
ASSETS = ROOT / "rust/browser/target/assets"
REFERENCE = Path(os.environ.get("VALETUDO_ORIGINAL", ROOT)).resolve() / "frontend/build"
WASM = "/valetudo_bg.wasm"


def launch(folder, **options):
    return subprocess.Popen(
        [folder / "valetudo"],
        cwd=folder,
        stderr=subprocess.PIPE,
        text=True,
        env={"PATH": "", "TMPDIR": str(folder), "PORT": "0", **options},
    )


@contextmanager
def running(folder, **options):
    with launch(folder, **options) as proc:
        try:
            assert select.select([proc.stderr], [], [], 10)[0], (
                "simulator startup timed out"
            )
            line = proc.stderr.readline()
            match = re.search(r"http://127\.0\.0\.1:(\d+)", line)
            assert match, line
            yield int(match[1])
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=7)
            except subprocess.TimeoutExpired:
                proc.kill()
                raise
            assert proc.returncode == 0, proc.stderr.read()
    assert {p.name for p in folder.iterdir()} == {"valetudo"}


def request(
    port, path, status=200, method="GET", body=None, *, versioned=True, **headers
):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
    try:
        conn.request(method, path, body, headers)
        reply = conn.getresponse()
        data = reply.read()
        assert reply.status == status, (path, reply.status, data[:100])
        # express.json rejects malformed input before VersionMiddleware runs.
        if not versioned:
            assert reply.getheader("X-Valetudo-Version") is None
        else:
            assert reply.getheader("X-Valetudo-Version")
        return reply.headers, data
    finally:
        conn.close()


def bundle(port):
    files = sorted(p for p in ASSETS.rglob("*") if p.is_file())
    for file in files:
        assert (
            call(port, "/" + file.relative_to(ASSETS).as_posix()) == file.read_bytes()
        ), file
    assert call(port, "/") == (ASSETS / "index.html").read_bytes()
    js, _ = request(port, "/valetudo.js")
    assert js.get_content_type() == "text/javascript"
    wasm, data = request(port, WASM)
    assert wasm.get_content_type() == "application/wasm"
    assert data[:8] == b"\0asm\x01\0\0\0"
    headers, compressed = request(port, WASM, **{"Accept-Encoding": "gzip"})
    assert headers["Content-Encoding"] == "gzip" and gzip.decompress(compressed) == data
    assert request(port, WASM, method="HEAD")[1] == b""
    assert request(port, WASM, 304, **{"If-None-Match": wasm["ETag"]})[1] == b""
    headers, body = request(
        port, WASM, 304, Range=f"bytes={len(data)}-", **{"If-None-Match": wasm["ETag"]}
    )
    assert not body and "Content-Range" not in headers
    assert request(
        port, WASM, **{"If-Modified-Since": wasm["Last-Modified"], "Cache-Control": "no-cache"}
    )[1] == data
    headers, magic = request(port, WASM, 206, Range="bytes=0-7")
    assert magic == data[:8] and headers["Content-Range"] == f"bytes 0-7/{len(data)}"
    for validator in (wasm["ETag"], wasm["Last-Modified"]):
        assert request(port, WASM, 206, Range="bytes=8-", **{"If-Range": validator})[1] == data[8:]
    headers, full = request(port, WASM, Range="bytes=8-", **{"If-Range": '"previous-build"'})
    assert "Content-Range" not in headers and full == data
    # The original Express error middleware turns unsatisfiable ranges into a 500.
    assert (
        request(port, WASM, 500, Range=f"bytes={len(data)}-")[0]["Content-Range"]
        == f"bytes */{len(data)}"
    )
    pages = {
        p.read_bytes() for p in (ROOT / "backend/lib/webserver/res/404").glob("*.html")
    }
    for path in ("/missing.wasm", "/api/v2/missing", "/config.json", "/../config.json"):
        assert call(port, path, 404) in pages, path
    print(
        f"Matched {len(files)} packaged files, MIME types, HEAD, validators, ranges and 404s"
    )


def api(port):
    assert json.loads(call(port, "/api/v2/robot"))
    assert "BasicControlCapability" in json.loads(
        call(port, "/api/v2/robot/capabilities")
    )
    command = "/api/v2/robot/capabilities/BasicControlCapability"
    headers = {"Content-Type": "application/json"}
    assert (
        request(port, command, 500, "PUT", "{", versioned=False, **headers)[1]
        == b"Internal Server Error"
    )
    assert (
        request(port, command, 400, "PUT", '{"action":"unknown"}', **headers)[1]
        == b"Bad Request"
    )
    call(
        port,
        AUTH,
        body={"enabled": True, "username": "operator", "password": "only-a-test"},
    )
    for path in ("/", WASM, "/api/v2/robot"):
        assert request(port, path, 401)[0]["WWW-Authenticate"] == "Basic"
    assert call(port, WASM, headers=CREDS) == (ASSETS / WASM[1:]).read_bytes()


def run():
    with tempfile.TemporaryDirectory(dir=DIST.parent) as tmp:
        folder = Path(tmp)
        shutil.copy2(DIST, folder / "valetudo")
        with running(folder) as port:
            # A plain Cargo binary could also find this checkout's build.
            # Prove we are exercising a distinct, freshly extracted tree.
            roots = list(folder.glob("*/browser"))
            assert len(roots) == 1 and roots[0].parent.stat().st_mode & 0o077 == 0
            assert (roots[0] / "index.html").read_bytes() == (
                ASSETS / "index.html"
            ).read_bytes()
            bundle(port)
            api(port)
        with socket.socket() as peer, running(folder) as port:
            peer.bind(("127.0.0.1", 0))
            peer.listen()
            peer.settimeout(8)
            mqtt_lifecycle(port, peer)
        print("Packaged MQTT commands, maps, reconnect and clean disconnect passed")
        for options, reason in [
            ({"PORT": "65536"}, "ParseIntError"),
            ({"VALETUDO_ASSETS": str(folder / "absent")}, "index.html"),
            ({"VALETUDO_ASSETS": ""}, "index.html"),
        ]:
            with launch(folder, **options) as proc:
                try:
                    _, error = proc.communicate(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    raise
                assert proc.returncode != 0 and reason in error, error
        if REFERENCE.joinpath("index.html").is_file():
            with running(folder, VALETUDO_ASSETS=str(REFERENCE)) as port:
                assert not list(folder.glob("*/browser"))
                assert call(port, "/") == (REFERENCE / "index.html").read_bytes()
                call(port, WASM, 404)
                assert json.loads(call(port, "/api/v2/robot"))
            print("Explicit reference browser passed")
        else:
            print("Reference comparison unavailable (frontend/build absent)")
        with patch.dict(os.environ, PATH="", TMPDIR=str(folder), clear=True):
            smoke(folder, binary=folder / "valetudo")
    print(
        "Relocation, API errors, auth, restart, SSE, startup failures and cleanup passed"
    )


if __name__ == "__main__":
    run()
