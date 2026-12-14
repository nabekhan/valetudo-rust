"""Run the built application with disposable MiIO peers and no device files."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import tempfile

from smoke import BINARY, call


@contextmanager
def instance(path):
    env = {**os.environ, "PORT": "0", "VALETUDO_HUMAN_READABLE_SYSTEM_ID": "fixture"}
    env.pop("VALETUDO_ASSETS", None)
    env.pop("VALETUDO_CONFIG_PATH", None)
    if path:
        env["VALETUDO_CONFIG_PATH"] = str(path)
    with subprocess.Popen([BINARY], stderr=subprocess.PIPE, text=True, env=env) as proc:
        try:
            first = proc.stderr.readline()
            match = re.search(r"running at http://127\.0\.0\.1:(\d+)", first)
            assert match, first
            yield int(match[1])
        finally:
            proc.terminate()
            try:
                code = proc.wait(timeout=4)
            except subprocess.TimeoutExpired:
                proc.kill()
                raise
            assert code == 0, proc.stderr.read()


def initialization_failure(folder, path, port):
    log = folder / "startup.log"
    config = {
        "embedded": False,
        "robot": {
            "implementation": "RoborockS7ValetudoRobot",
            "implementationSpecificConfig": {
                "localPort": port, "localSecret": "invalid-test-token", "deviceId": 9,
                "cloudSecret": "29"*16, "cloudPort": 0, "uploadPort": 0,
            },
        },
    }
    raw = json.dumps(config)
    path.write_text(raw)
    result = subprocess.run(
        [BINARY], capture_output=True, text=True, timeout=5,
        env={"PORT": "0", "TMPDIR": str(folder), "VALETUDO_CONFIG_PATH": str(path),
             "VALETUDO_LOG_PATH": str(log)},
    )
    assert result.returncode == 1 and path.read_text() == raw
    assert "running at" not in result.stderr
    for output in (result.stderr, log.read_text()):
        assert "[ERROR] Error while initializing robot implementation. Shutting down" in output, output
        assert "invalid-test-token" not in output and "29"*16 not in output


def run():
    with instance(None) as port:
        assert json.loads(call(port, "/api/v2/robot"))["implementation"] == "MockValetudoRobot"
        call(port, "/gslb", 404)
    with tempfile.TemporaryDirectory() as directory, socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as peer:
        peer.bind(("127.0.0.1", 0))
        peer.settimeout(3)
        path = Path(directory) / "settings.json"
        initialization_failure(Path(directory), path, peer.getsockname()[1])
        for model in ("RoborockS7ValetudoRobot", "DreameD9ValetudoRobot", "ViomiV8ValetudoRobot"):
            config = {
                "embedded": False,
                "robot": {
                    "implementation": model,
                    "implementationSpecificConfig": {
                        "ip": "127.0.0.1",
                        "localPort": peer.getsockname()[1],
                        "cloudPort": 0,
                        "uploadPort": 0,
                        "deviceId": "-9",
                        "localSecret": "29" * 16,
                        "cloudSecret": "2a" * 16,
                    },
                },
            }
            original = json.dumps(config)
            path.write_text(original)
            with instance(path) as port:
                packet, address = peer.recvfrom(128)
                assert address[0] == "127.0.0.1"
                assert packet == bytes.fromhex("21310020" + "ff" * 28)
                assert json.loads(call(port, "/api/v2/robot"))["implementation"] == model
                assert json.loads(call(port, "/api/v2/events")) == []
                endpoint = json.loads(call(port, "/gslb"))["info"]["host_list"][0]
                assert endpoint["ip"] == "127.0.0.1" and endpoint["port"] > 0
                call(port, "/api/v2/robot/capabilities/NoSuchCapability", 404)
            assert path.read_text() == original
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as released:
                released.bind((endpoint["ip"], endpoint["port"]))


if __name__ == "__main__":
    run()
    print("Passed default simulator and three standalone MiIO launches, handshake and teardown")
