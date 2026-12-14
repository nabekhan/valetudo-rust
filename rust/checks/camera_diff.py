"""Compare a supervised helper with the real Node manager and exercise HTTP and Wasm."""
import argparse
from contextlib import closing
import http.client
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import time

from browser_vendor import BROWSER, session
from smoke import BINARY, ROOT, call

CAP = "/api/v2/robot/capabilities/DuststreamingCapability"
CONFIG = "/api/v2/valetudo/config/duststreaming"
PACKET = bytes(range(188))


def wait_until(test):
    deadline = time.monotonic() + 7
    while not test():
        assert time.monotonic() < deadline, "helper did not reach expected state"
        time.sleep(0.025)


def stream(port, timeout=9):
    client = http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)
    client.request("GET", CAP + "/stream")
    response = client.getresponse()
    assert response.status == 200, response.status
    assert response.getheader("Content-Type") == "video/MP2T"
    assert response.getheader("X-Accel-Buffering") == "no"
    assert response.getheader("Cache-Control") == "no-cache"
    return response


def starts(folder):
    return [json.loads(line) for line in (folder / "starts").read_text().splitlines()]


def reaped(folder, mode):
    [(pid, argv)] = starts(folder)
    if mode != "exit":
        wait_until((folder / "terminated").exists)
        assert int((folder / "terminated").read_text()) == pid
    def gone():
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return True
        return False
    wait_until(gone)
    return argv


def exercise(folder, mode, source):
    binary = folder / "valetudo"
    shutil.copyfile(source, binary)
    binary.chmod(0o700)
    helper = folder / "duststreamer"
    helper.write_text(f"#!{sys.executable}\n" + Path(__file__).with_name("camera_peer.py").read_text())
    helper.chmod(0o700)
    (folder / "mode").write_text("error" if mode == "recover" else mode)
    (folder / "stream").write_bytes(
        (BROWSER / "tests/camera.mpegts").read_bytes() if mode == "browser" else PACKET)
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as reserved:
        reserved.bind(("127.0.0.1", 0))
        address = reserved.getsockname()
    compare = mode in ("play", "error", "exit", "stubborn", "recover")
    if compare:
        reference = subprocess.run(
            ["node", str(Path(__file__).with_name("camera_reference.cjs")), str(helper),
             str(address[1]), mode], check=True, capture_output=True, text=True, timeout=75 if mode == "recover" else 13)
        expected = json.loads(reference.stdout)
        args = reaped(folder, mode)
        (folder / "starts").unlink()
        (folder / "terminated").unlink(missing_ok=True)
    device = {
        "files": {"/mnt/default/device.conf": "model=roborock.vacuum.a51\ndid=9\nkey=test"},
        "camera": {"port": address[1], "supervise": True},
    }
    with session(folder, binary, device) as (port, _):
        def installed():
            return json.loads(call(port, CAP + "/properties"))["duststreamerInstalled"]
        call(port, CAP + "/stream", status=403)
        assert installed() and not (folder / "starts").exists()
        call(port, CONFIG, body={"enabled": True})
        helper.chmod(0o600)
        assert not installed()
        call(port, CAP + "/stream", status=503)
        helper.chmod(0o700)
        assert installed() and not (folder / "starts").exists()
        if mode in ("bind-failure", "spawn-failure"):
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as conflict:
                if mode == "bind-failure":
                    conflict.bind(address)
                else:
                    helper.write_text(f"#!{folder}/missing-interpreter\n")
                # Express has already flushed the successful stream headers.
                with stream(port) as client:
                    assert client.read() == b""
            assert installed() and not (folder / "starts").exists()
            call(port, CAP + "/stream", status=503)
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as released:
                released.bind(address)
            print("Duststreamer", mode, "passed integration")
            return
        if mode == "browser":
            subprocess.run(["node", "tests/dom/camera-vendor.mjs", str(port)],
                           cwd=BROWSER, timeout=25, check=True)
            assert not installed()
            call(port, CAP + "/stream", status=403)
        elif mode in ("play", "shutdown"):
            clients = [stream(port) for _ in range(5)]
            assert len(clients[0].read()) % len(PACKET) == 0
            for client in clients[1:]:
                packet = client.read(len(PACKET))
                assert packet == PACKET
            if mode == "play":
                call(port, "/_killswitch/camera")
                assert not installed()
                call(port, CAP + "/stream", status=503)
                for client in clients[1:]:
                    assert len(client.read()) % len(PACKET) == 0
                actual = {"packet": packet.hex()}
        else:
            start = time.monotonic()
            with stream(port, timeout=20 if mode == "startup" else 9) as client:
                assert client.read() == b""
            elapsed = time.monotonic() - start
            if mode == "startup":
                assert 14.9 < elapsed < 19, elapsed
            elif mode in ("silent", "stubborn"):
                assert 4.9 < elapsed < 8, elapsed
            else:
                assert elapsed < 3, elapsed
            assert installed()
            with closing(http.client.HTTPConnection("127.0.0.1", port, timeout=3)) as retry:
                retry.request("GET", CAP + "/stream")
                status = retry.getresponse().status
            assert status == 503
            actual = {"packet": None, "available": status == 200}
            if mode == "recover":
                assert reaped(folder, mode) == args
                (folder / "mode").write_text("play")
                (folder / "starts").unlink()
                (folder / "terminated").unlink()
                time.sleep(61)
                assert not (folder / "starts").exists()
                with stream(port) as second:
                    recovered = second.read(len(PACKET))
                    assert recovered == PACKET
                    actual["recovered"] = second.status == 200
                    call(port, "/_killswitch/camera")
        if mode != "shutdown":
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as released:
                released.bind(address)
    observed_args = reaped(folder, mode)
    if compare:
        assert observed_args == args, (observed_args, args)
        assert actual == expected, (actual, expected)
    print("Duststreamer", mode, "passed", "against original" if compare else "integration")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--package", action="store_true")
    parser.add_argument("modes", nargs="*")
    options = parser.parse_args()
    for scenario in options.modes or [
        "play", "error", "exit", "silent", "stubborn", "shutdown",
        "bind-failure", "spawn-failure", "browser",
    ]:
        with tempfile.TemporaryDirectory(dir=ROOT/"rust/app/target") as tmp:
            exercise(Path(tmp), scenario, ROOT/"rust/app/target/dist/valetudo" if options.package else BINARY)
