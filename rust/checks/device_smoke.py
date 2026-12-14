"""Check the embedded entry point with disposable local firmware and a supervisor checkpoint."""
import json
import os
from pathlib import Path
import socket
import sys
import tempfile
from unittest.mock import patch

from smoke import ROOT, call, simulator
from vendor_smoke import packet


def run(binary):
    with tempfile.TemporaryDirectory() as tmp, socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as peer:
        home = Path(tmp).resolve()
        peer.bind(("127.0.0.1", 0))
        peer.settimeout(5)
        config = home / "config.json"
        config.write_text(json.dumps({
            "embedded": True,
            "robot": {"implementation": "auto", "implementationSpecificConfig": {}},
            "networkAdvertisement": {"enabled": False},
            "ntpClient": {"enabled": False, "server":"127.0.0.1","port":123,"interval":28800000,"timeout":10000},
        }))
        transport = home / "transport.json"
        transport.write_text(json.dumps({
            "deviceId": 9, "localSecret": "29" * 16, "cloudSecret": "2a" * 16,
            "localPort": peer.getsockname()[1], "cloudPort": 0, "uploadPort": 0,
        }))
        transport.chmod(0o600)
        device = home / "observations.json"
        device.write_text(json.dumps({"files": {
            "/etc/miio/device.conf": "did=9\nkey=test\nmodel=viomi.vacuum.v8",
            "/etc/YMsave01/os-release": "VIOMI_VERSION=1.2_3456",
        }}))
        recovery = home / "recovery"
        recovery.mkdir(mode=0o700)
        marker = recovery / "valetudo_phnx_cycle.json"
        history = [{"reason": "memory_usage", "timestamp": 100,
                    "metaData": {"description": "supervisor test"}}]
        marker.write_text(json.dumps({"settings": str(config), "cycle": json.dumps({
            "generation": 0, "history": history,
        })}))
        with patch.dict(os.environ, clear=True, PATH=os.defpath, TMPDIR=tmp,
                        VALETUDO_DEVICE_PATH=str(device), VALETUDO_TRANSPORT_PATH=str(transport), VALETUDO_RECOVERY_DIR=str(recovery)):
            with simulator(config, binary=binary) as port:
                data, addr = peer.recvfrom(64)
                assert data == bytes.fromhex("21310020" + "ff" * 28)
                peer.sendto(packet(), addr)
                read = lambda path: json.loads(call(port, "/api/v2/" + path))
                assert read("robot")["implementation"] == "ViomiV8ValetudoRobot"
                assert read("robot/properties")["firmwareVersion"] == "3456"
                assert read("networkadvertisement/properties")["port"] == port
                assert read("events")[0]["description"] == "supervisor test"
                assert not marker.exists()
                assert "localSecret" not in config.read_text()
                assert "cloudSecret" not in config.read_text()
    print("Embedded boot, profile selection, firmware version, HTTP port and recovery passed")


if __name__ == "__main__":
    run(Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else ROOT / "rust/app/target/dist/valetudo")
