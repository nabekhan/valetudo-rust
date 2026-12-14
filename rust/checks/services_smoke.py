"""Exercise the explicit embedded mock with disposable UDP peers and SIGTERM."""
import json
import os
from pathlib import Path
import re
import socket
import struct
import tempfile
import time
from unittest.mock import patch

from smoke import ROOT, call, simulator


def udp():
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind(("127.0.0.1", 0))
    sock.settimeout(3)
    return sock


def endpoint(sock):
    return f"127.0.0.1:{sock.getsockname()[1]}"


def run(folder, ntp, dns, search):
    path = Path(folder) / "settings.json"
    clock = {
        "enabled": False, "server": "127.0.0.1", "port": ntp.getsockname()[1],
        "interval": 120000, "timeout": 2000,
    }
    path.write_text(json.dumps({
        "embedded": True,
        "robot": {"implementation": "MockValetudoRobot"},
        "ntpClient": clock,
        "networkAdvertisement": {"enabled": True},
    }))
    fixture = {
        "bonjourPeer": endpoint(dns),
        "ntpPeer": endpoint(ntp),
        "interfaceMac": [2, 0, 0, 0, 0, 1],
    }
    with patch.dict(os.environ, VALETUDO_SERVICE_FIXTURE=json.dumps(fixture)), simulator(path) as port:
        data, mdns = dns.recvfrom(4096)
        assert b"_valetudo" in data and b"_http" in data
        logs = call(port, "/api/v2/valetudo/log/content")
        match = re.search(rb"SSDP fixture listening at 127\.0\.0\.1:(\d+)", logs)
        assert match, logs
        ssdp = ("127.0.0.1", int(match[1]))
        search.sendto(b"M-SEARCH * HTTP/1.1\r\nST: upnp:rootdevice\r\n\r\n", ssdp)
        reply, sender = search.recvfrom(4096)
        assert sender == ssdp
        assert f"http://127.0.0.1:{port}/_ssdp/valetudo.xml".encode() in reply
        identity = reply.split(b"USN: ")[1].split(b"::")[0]
        assert identity in call(port, "/_ssdp/valetudo.xml")

        clock["enabled"] = True
        call(port, "/api/v2/ntpclient/config", body=clock)
        packet, client = ntp.recvfrom(1024)
        assert packet == bytes([27]) + bytes(47)
        # The original decoder reads the integer and fraction at offsets 32 and 40.
        response = bytes(32) + struct.pack("!IIII", 2208988810, 0, 2**31, 0)
        ntp.sendto(response, client)
        for _ in range(100):
            status = json.loads(call(port, "/api/v2/ntpclient/status"))
            if status["state"]["__class"] == "ValetudoNTPClientSyncedState":
                break
            time.sleep(0.01)
        assert status["state"]["timestamp"] == "1970-01-01T00:00:10.500Z", status
        assert status["robotTime"].startswith("1970-01-01T00:00:")
        assert json.loads(path.read_text())["ntpClient"] == clock

    goodbye, sender = dns.recvfrom(4096)
    assert sender == mdns and b"_valetudo" in goodbye
    for address in [mdns, ssdp, client]:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as released:
            released.bind(address)
    print("Passed embedded mock DNS-SD, SSDP/XML, NTP reconfiguration and SIGTERM port cleanup")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=ROOT / "rust/app/target") as directory:
        with udp() as time_peer, udp() as dns_peer, udp() as ssdp_client:
            run(directory, time_peer, dns_peer, ssdp_client)
