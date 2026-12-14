"""Exercise all five native packages on loopback, without embedded device access."""

import json
import os
import socket
import subprocess
import tempfile
from functools import partial
from pathlib import Path
from unittest.mock import patch

import map_diff
from smoke import ROOT, call, simulator

DIST = ROOT / "rust/app/target/dist"
MODELS = json.loads((ROOT / "rust/robot/src/profiles.json").read_text())["models"]
MIIO = {
    "roborock": (
        "RoborockS7ValetudoRobot",
        "roborock/res/map/S6_FW2652_with_active_segment_and_no_mop_zone.bin",
    ),
    "dreame": (
        "DreameD9ValetudoRobot",
        "dreame/res/map/z10_1056_virtual_restrictions.bin",
    ),
    "viomi": ("ViomiV8ValetudoRobot", "3irobotix/res/map/converted_3790.bin"),
}
J12 = "MideaJ12UltraValetudoRobot"
MOCK = "MockValetudoRobot"


def settings(file, name, extra):
    file.write_text(
        json.dumps(
            {
                "embedded": False,
                "robot": {
                    "implementation": name,
                    "implementationSpecificConfig": extra,
                },
            }
        )
    )


def deny(binary, file, name):
    env = {"PATH": os.environ["PATH"], "PORT": "0"}
    if name:
        settings(file, name, {})
        before = file.read_bytes()
        env["VALETUDO_CONFIG_PATH"] = str(file)
    result = subprocess.run(
        [binary], env=env, capture_output=True, timeout=5, check=False
    )
    assert (
        result.returncode != 0
        and (b"find implementation" if name else b"VALETUDO_CONFIG_PATH")
        in result.stderr
    ), (binary, name, result.stderr)
    if name:
        assert file.read_bytes() == before


def midea(binary, folder, file):
    key, cert = folder / "test.key", folder / "test.pem"
    config = folder / "openssl.cnf"
    config.write_text(
        "[req]\ndistinguished_name=dn\nx509_extensions=ca\n[dn]\n[ca]\nbasicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign\n"
    )
    subprocess.run(
        [
            "openssl",
            "req",
            "-new",
            "-x509",
            "-nodes",
            "-newkey",
            "rsa:2048",
            "-keyout",
            key,
            "-out",
            cert,
            "-subj",
            "/CN=Local test",
            "-days",
            "1",
            "-config",
            config,
        ],
        check=True,
        capture_output=True,
    )
    settings(
        file,
        J12,
        {
            "mqttPort": 0,
            "httpsPort": 0,
            "keyPem": subprocess.check_output(
                ["openssl", "pkcs8", "-topk8", "-nocrypt", "-in", key], text=True
            ),
            "caPem": cert.read_text(),
        },
    )
    with simulator(file, binary=binary) as port:
        assert json.loads(call(port, "/api/v2/robot"))["implementation"] == J12


def verify(vendor, binary):
    data = binary.read_bytes()
    expected = {
        m["implementation"]
        for m in MODELS
        if vendor == "universal"
        or ("roborock" if m["firmware"] == "rrInfo" else m["firmware"]) == vendor
    }
    # Look for registry entries, not model names in diagnostic messages.
    present = {
        m["implementation"]
        for m in MODELS
        if ('"implementation":"' + m["implementation"] + '"').encode() in data
    }
    assert expected == present, (vendor, expected ^ present)
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        file = folder / "config.json"
        if vendor == "universal":
            settings(file, MOCK, {})
            with simulator(file, binary=binary) as port:
                assert json.loads(call(port, "/api/v2/robot"))["implementation"] == MOCK
        else:
            deny(binary, file, None)
            for name in [MOCK, J12, *(m for m, _ in MIIO.values())]:
                if name not in expected:
                    deny(binary, file, name)
            if vendor in MIIO:
                with (
                    socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as peer,
                    patch.object(
                        map_diff, "simulator", partial(simulator, binary=binary)
                    ),
                ):
                    map_diff.compare(*MIIO[vendor], peer, file)
            else:
                midea(binary, folder, file)
    print(f"{vendor}: {len(expected)} model registrations, {len(data):,} bytes")


if __name__ == "__main__":
    with patch.dict(os.environ, {"PATH": os.environ["PATH"]}, clear=True):
        for vendor in [*MIIO, "midea", "universal"]:
            verify(
                vendor,
                DIST / ("valetudo" if vendor == "universal" else f"valetudo-{vendor}"),
            )
