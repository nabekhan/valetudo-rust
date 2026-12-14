"""Run the release Wasm dashboard against native S7 and S8 sessions and a synthetic MiIO peer."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import json
import os
from pathlib import Path
import select
import socket
import subprocess
import tempfile
from threading import Event
from unittest.mock import patch

from smoke import BINARY, ROOT, simulator, call
from vendor_smoke import packet, read_request

BROWSER = ROOT / "rust/browser"


def serve(peer, endpoint, stopped):
    methods = []
    while not stopped.is_set():
        if not select.select([peer], [], [], 0.1)[0]:
            continue
        msg = read_request(peer, endpoint)
        method = msg["method"]
        methods.append(method)
        result = ["ok"]
        if method == "get_status":
            result = [{"state": 3, "battery": 86, "fan_power": 102}]
        elif method == "get_room_mapping":
            result = [[16, "Hall"], [17, "Study"]]
        elif method == "app_segment_clean":
            assert msg["params"] == [{"segments": [17, 16], "repeat": 2, "clean_order_mode": 1}], msg
        elif method in ("app_start", "app_pause"):
            assert msg["params"] == [], msg
            if method == "app_pause":
                error = {"code": -2, "message": "synthetic busy"}
                peer.sendto(packet({"id": msg["id"], "error": error}), endpoint)
                continue
        else:
            assert method == "get_fresh_map_v1", msg
        peer.sendto(packet({"id": msg["id"], "result": result}), endpoint)
    return methods


@contextmanager
def session(folder, binary, device=None):
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as peer:
        peer.bind(("127.0.0.1", 0))
        peer.settimeout(5)
        with socket.socket() as reserved:
            reserved.bind(("127.0.0.1", 0))
            upload = reserved.getsockname()[1]
        config = folder / "settings.json"
        config.write_text(json.dumps({
            "embedded": device is not None, "oobe": {"welcomeDialogDismissed": True},
            "robot": {
                "implementation": "auto" if device else "RoborockS7ValetudoRobot",
                "implementationSpecificConfig": {
                    "deviceId": 9, "localSecret": "29"*16, "cloudSecret": "29"*16,
                    "ip": "127.0.0.1", "localPort": peer.getsockname()[1],
                    "cloudPort": 0, "uploadPort": upload,
                },
            },
            "networkAdvertisement": {"enabled": False},
        }))
        env = {"TMPDIR": str(folder), "PATH": os.environ["PATH"]}
        if device:
            env["VALETUDO_SERVICE_FIXTURE"] = json.dumps({"device":device})
        with patch.dict(os.environ, env, clear=True):
            with simulator(config, binary=binary) as port:
                hello, endpoint = peer.recvfrom(64)
                assert hello == bytes.fromhex("21310020" + "ff"*28) and endpoint[0] == "127.0.0.1"
                peer.sendto(packet(), endpoint)
                # Node loads the generated source-phase imports from disk.
                # Verify the server is serving exactly those same artifacts.
                for asset in ("valetudo.js", "valetudo_bg.wasm"):
                    assert call(port, "/" + asset) == (BROWSER / "target/assets" / asset).read_bytes(), asset
                stopped = Event()
                with ThreadPoolExecutor(max_workers=1) as worker:
                    task = worker.submit(serve, peer, endpoint, stopped)
                    try:
                        yield port, upload
                    finally:
                        stopped.set()
                        methods = task.result(timeout=5)
                if not device:
                    assert methods.count("app_segment_clean") == methods.count("app_start") == 1, methods
                    assert methods.count("app_pause") == 1
                    assert (methods.index("get_room_mapping") < methods.index("app_start")
                            < methods.index("app_pause") < methods.index("app_segment_clean"))
                    print("S7 MiIO wire operations", methods)


def dashboard(folder, binary):
    with session(folder, binary) as (port, upload):
        cloud = json.loads(call(port, "/gslb"))["info"]["host_list"][0]
        assert cloud["ip"] == "127.0.0.1"
        subprocess.run(
            ["node", "tests/dom/vendor.mjs", str(port), str(upload), str(cloud["port"])],
            cwd=BROWSER, timeout=35, check=True,
        )


def camera(folder, binary):
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sender:
        sender.bind(("127.0.0.1", 0))
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as reserved:
            reserved.bind(("127.0.0.1", 0))
            address = reserved.getsockname()
        device = {
            "files": {"/mnt/default/device.conf": "model=roborock.vacuum.a51\ndid=9\nkey=test"},
            "camera": {"port": address[1], "peer": f"127.0.0.1:{sender.getsockname()[1]}"},
        }
        cap = "/api/v2/robot/capabilities/DuststreamingCapability"
        with session(folder, binary, device) as (port, _):
            assert json.loads(call(port, "/api/v2/robot"))["implementation"] == "RoborockS8ValetudoRobot"
            call(port, cap+"/stream", status=403)
            call(port, "/api/v2/valetudo/config/duststreaming", body={"enabled":True})
            stream = (BROWSER / "tests/camera.mpegts").read_bytes()
            stopped = Event()

            def transmit():
                # Keep transport packets intact and stay below a normal MTU.
                chunk = 7 * 188
                while True:
                    for pos in range(0, len(stream), chunk):
                        if stopped.wait(0.008):
                            return
                        sender.sendto(stream[pos:pos+chunk], address)

            with ThreadPoolExecutor(max_workers=1) as worker:
                task = worker.submit(transmit)
                try:
                    subprocess.run(["node", "tests/dom/camera-vendor.mjs", str(port)],
                                   cwd=BROWSER, timeout=25, check=True)
                finally:
                    stopped.set()
                    task.result(timeout=5)
            call(port, cap+"/stream", status=403)
            assert json.loads(call(port, cap+"/properties"))["duststreamerInstalled"] is False
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as released:
                released.bind(address)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--package", action="store_true", help="exercise the standalone release")
    executable = ROOT / "rust/app/target/dist/valetudo" if parser.parse_args().package else BINARY
    for scenario in (dashboard, camera):
        with tempfile.TemporaryDirectory() as directory:
            scenario(Path(directory), executable)
