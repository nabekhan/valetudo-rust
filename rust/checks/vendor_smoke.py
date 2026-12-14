"""Exercise automatic vendor selection and Phoenix through the built process."""
from hashlib import md5
import http.client
from http.server import HTTPServer
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import tempfile
from threading import Thread
from unittest.mock import patch

from smoke import ROOT, call, simulator
from updater_smoke import Mirror, UPDATE, wait_for


# Encode only synthetic replies. OpenSSL provides an independent CBC implementation.
TOKEN = bytes.fromhex("29" * 16)
KEY = md5(TOKEN).digest()
IV = md5(KEY + TOKEN).digest()


def crypt(direction, data):
    return subprocess.run(
        ["openssl", "enc", "-aes-128-cbc", direction, "-nosalt", "-K", KEY.hex(), "-iv", IV.hex()],
        input=data, stdout=subprocess.PIPE, check=True
    ).stdout


def packet(message=None):
    data = b"" if message is None else crypt("-e", json.dumps(message).encode())
    header = struct.pack(">HHIII", 0x2131, 32 + len(data), 0, 9, 42)
    return header + md5(header + TOKEN + data).digest() + data


def read_request(peer, endpoint):
    data, sender = peer.recvfrom(2048)
    assert sender == endpoint and data[:2] == b"\x21\x31"
    assert data[16:32] == md5(data[:16] + TOKEN + data[32:]).digest()
    return json.loads(crypt("-d", data[32:]))


def reply_to_update_poll(peer, endpoint):
    query = read_request(peer, endpoint)
    assert query["method"] == "get_prop"
    assert query["params"][:4] == ["run_state", "mode", "err_state", "battary_life"]
    peer.sendto(packet({"id": query["id"], "result": [5, 0, 0, 100]}), endpoint)


def exercise(folder, firmware, mirror):
    firmware.bind(("127.0.0.1", 0))
    firmware.settimeout(4)
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        upload = listener.getsockname()[1]
    settings = folder / "settings.json"
    settings.write_text(json.dumps({
        "embedded": True,
        "robot": {
            "implementation": "auto",
            "implementationSpecificConfig": {
                "deviceId": 9, "localSecret": "29" * 16, "cloudSecret": "2a" * 16,
                "localPort": firmware.getsockname()[1], "cloudPort": 0, "uploadPort": upload,
            },
        },
        "ntpClient": {"enabled": False, "server": "127.0.0.1", "port": 123,
                      "interval": 28800000, "timeout": 10000},
        "networkAdvertisement": {"enabled": False},
    }))
    options = {
        "updatePeer": f"127.0.0.1:{mirror}", "phoenix": True,
        "temporary": 0, "shared": 25 << 20, "capacity": 80 << 20,
        "totalMemory": 512 << 20, "rss": 32 << 20,
        "device": {
            "files": {
                "/etc/miio/device.conf": "did=9\nkey=test\nmodel=viomi.vacuum.v8",
                "/etc/YMsave01/os-release": "VIOMI_VERSION=1.2_3456",
            },
            "scan": "BSS 02:00:00:00:00:01(on wlan0)\n SSID: Lab\n signal: -70 dBm",
            "link": "Not connected.",
        },
    }
    robot = "/api/v2/robot"
    scan = robot + "/capabilities/WifiScanCapability"
    rooms = robot + "/capabilities/MapSegmentationCapability"
    url = robot + "/state/map"
    cycle = {"generation": 0, "history": [
        {"reason": "memory_usage", "timestamp": 100, "metaData": {"description": "fixture"}}
    ]}
    with patch.dict(os.environ, TMPDIR=str(folder), VALETUDO_SERVICE_FIXTURE=json.dumps(options),
                    VALETUDO_PHOENIX_CYCLE_DATA=json.dumps(cycle)), simulator(settings) as port:
        def read(path):
            return json.loads(call(port, path))

        def check_boot():
            data, addr = firmware.recvfrom(64)
            assert addr[0] == "127.0.0.1"
            assert data == bytes.fromhex("21310020" + "ff" * 28)
            firmware.sendto(packet(), addr)
            assert read(robot)["implementation"] == "ViomiV8ValetudoRobot"
            assert read(robot + "/properties") == {"firmwareVersion": "3456"}
            assert read(scan)[0]["details"]["ssid"] == "Lab"
            assert read("/api/v2/networkadvertisement/properties")["port"] == port

            return addr

        endpoint = check_boot()
        data = (ROOT / "backend/test/lib/robots/3irobotix/res/map/converted_3790.bin").read_bytes()
        conn = http.client.HTTPConnection("127.0.0.1", upload, timeout=5)
        try:
            conn.request("PUT", "/api/miio/fds_upload_handler/map", data)
            reply = conn.getresponse()
            assert reply.status == 200 and reply.read() == b"OK"
        finally:
            conn.close()
        before = read(url)
        labels = read(rooms)
        assert labels and not before["metaData"].get("defaultMap")
        assert read("/api/v2/events")[0]["description"] == "fixture"
        for action, phase in [
            ("check", "ApprovalPending"), ("download", "ApplyPending"), ("apply", "Idle")
        ]:
            call(port, UPDATE, body={"action": action})
            if action == "check":
                reply_to_update_poll(firmware, endpoint)
            wait_for(port, phase)
        check_boot()
        after = read(url)
        assert after["metaData"].pop("nonce") != before["metaData"].pop("nonce")
        assert after == before and read(rooms) == labels
        events = read("/api/v2/events")
        assert events[0]["newVersion"] == "fixture" and events[0]["generation"] == 2
        assert events[1]["description"] == "fixture"
        assert json.loads(settings.read_text())["robot"]["implementation"] == "auto"
    with socket.socket() as released:
        released.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        released.bind(("127.0.0.1", upload))


if __name__ == "__main__":
    with HTTPServer(("127.0.0.1", 0), Mirror) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            with tempfile.TemporaryDirectory() as temp, socket.socket(
                socket.AF_INET, socket.SOCK_DGRAM
            ) as peer:
                exercise(Path(temp), peer, server.server_port)
        finally:
            server.shutdown()
            thread.join()
    print("Passed auto Viomi boot, scan, FDS, staged update and vendor Phoenix recovery")
