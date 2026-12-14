"""Compare HTTP state and controller counters to a disposable MQTT 3.1.1 peer."""
import argparse
import json
import socket
import tempfile
import time
import zlib
from pathlib import Path

from mqtt_smoke import packet
from smoke import ROOT, call, simulator

CONFIG = "/api/v2/valetudo/config/interfaces/mqtt"
STATUS = "/api/v2/mqtt/status"
VOLUME = "SpeakerVolumeControlCapability/value"
CONTROL = "BasicControlCapability/operation"


def status(port, state):
    deadline = time.monotonic() + 6
    while time.monotonic() < deadline:
        result = json.loads(call(port, STATUS))
        if result["state"] == state:
            return result["stats"]
        time.sleep(0.025)
    raise AssertionError((state, result))


def string(data, pos):
    start = pos + 2
    end = start + int.from_bytes(data[pos:start], "big")
    return data[start:end].decode(), end


class Broker:
    def __init__(self, listener, prefix, denied=()):
        self.denied = set(denied)
        self.removed = set()
        self.peer, address = listener.accept()
        assert address[0] == "127.0.0.1"
        self.peer.settimeout(8)
        self.peer.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        self.stream = self.peer.makefile("rb")
        self.prefix = prefix
        self.filters = set()
        self.messages = {}
        self.states = []
        control, data = packet(self.stream)
        assert control == 0x10 and data[6] == 4 and data[7] == 0xec
        self.client, pos = string(data, 10)
        for expected in (prefix+"$state", "lost", "fixture-user", "fixture-password"):
            actual, pos = string(data, pos)
            assert actual == expected
        assert pos == len(data)

    def close(self):
        self.stream.close()
        self.peer.close()

    def command(self, relative, value, retain=False):
        topic = (self.prefix + relative).encode()
        body = len(topic).to_bytes(2, "big") + topic + value.encode()
        assert len(body) < 128
        self.peer.sendall(bytes([0x30 + retain, len(body)]) + body)

    def read(self):
        control, data = packet(self.stream)
        if control == 0x82:
            grants = bytearray()
            pos = 2
            while pos < len(data):
                topic, pos = string(data, pos)
                assert topic.startswith(self.prefix) and topic not in self.filters
                self.filters.add(topic)
                assert data[pos] == 1
                grants.append(128 if topic in self.denied else 1)
                pos += 1
            self.peer.sendall(bytes([0x90, 2+len(grants)]) + data[:2] + grants)
        elif control == 0xa2:
            pos = 2
            while pos < len(data):
                topic, pos = string(data, pos)
                self.removed.add(topic)
                self.filters.remove(topic)
            self.peer.sendall(b"\xb0\x02" + data[:2])
        elif control >> 4 == 3:
            topic, pos = string(data, 0)
            if control & 6 == 2:
                self.peer.sendall(b"\x40\x02" + data[pos:pos+2])
                pos += 2
            value = data[pos:]
            if topic == self.prefix + "$state":
                assert control == 0x31
                self.states.append(value.decode())
            self.messages[topic] = value
        elif control == 0xe0:
            return False
        else:
            raise AssertionError(control)
        return True

    def wait(self, relative, expected=None):
        key = self.prefix + relative
        while key not in self.messages or (expected is not None and self.messages[key] != expected):
            assert self.read(), key
        return self.messages[key]

    def connect(self, resumed=False):
        self.peer.sendall(bytes([0x20, 2, resumed, 0]))
        self.wait("$state", b"ready")
        assert self.states == ["init", "ready"]
        assert self.prefix + CONTROL + "/set" in self.filters
        discovery = json.loads(self.messages["homeassistant/vacuum/unit/unit_vacuum/config"])
        assert discovery["command_topic"] == self.prefix + "hass/unit_vacuum/command"
        assert discovery["availability_topic"] == self.prefix + "$state"

    def shutdown(self):
        while self.read():
            pass
        assert not self.filters
        assert self.states[-4:] == ["init", "disconnected", "lost", "disconnected"]
        self.close()


def configure(port, listener):
    config = json.loads(call(port, CONFIG))
    config["enabled"] = True
    config["identity"]["identifier"] = "unit"
    config["customizations"]["topicPrefix"] = "first"
    connection = config["connection"]
    connection.update(host="127.0.0.1", port=listener.getsockname()[1])
    connection["authentication"]["credentials"].update(
        enabled=True, username="fixture-user", password="fixture-password")
    call(port, CONFIG, body=config)
    first = Broker(listener, "first/unit/")
    first.connect()
    assert first.prefix + VOLUME + "/set" not in first.filters
    first.command("hass/unit_vacuum/command", "START")
    first.command(CONTROL + "/set", "STOP", retain=True)
    return config, first


def check_original(port, listener):
    # MockBasicControlCapability mutates the status in place. ContainerEntity
    # therefore never notifies the original lazy status subscriber.
    config, first = configure(port, listener)
    raw = first.wait("MapData/map-data")
    png = first.wait("MapData/map-data-hass")
    assert json.loads(zlib.decompress(raw)) == json.loads(call(port, "/api/v2/robot/state/map"))
    assert png[-16-len(raw):-16] == raw
    first.command("FanSpeedControlCapability/preset/set", "turbo")
    first.wait("FanSpeedControlCapability/preset", b"turbo")
    attributes = json.loads(call(port, "/api/v2/robot/state/attributes"))
    assert any(a["__class"] == "StatusStateAttribute" and a["value"] == "cleaning" for a in attributes)
    assert b"StatusStateAttribute" not in first.messages[first.prefix + "$nodes"]
    assert first.prefix + "hass/unit_vacuum/state" not in first.messages
    stats = status(port, "ready")
    assert stats["messages"]["count"]["received"] == 3
    assert stats["messages"]["bytes"]["received"] == 149
    config["enabled"] = False
    call(port, CONFIG, body=config)
    first.shutdown()
    assert status(port, "disconnected")["connection"]["disconnects"] == 1


def exercise(port, listener):
    _, first = configure(port, listener)
    first.wait("StatusStateAttribute/status", b"cleaning")
    first.command("FanSpeedControlCapability/preset/set", "turbo")
    first.wait("FanSpeedControlCapability/preset", b"turbo")
    vacuum = json.loads(first.wait("hass/unit_vacuum/state"))
    while vacuum["fan_speed"] != "turbo":
        assert first.read()
        vacuum = json.loads(first.wait("hass/unit_vacuum/state"))
    assert vacuum["state"] == "cleaning"
    raw = first.wait("MapData/map-data")
    png = first.wait("MapData/map-data-hass")
    assert json.loads(zlib.decompress(raw)) == json.loads(call(port, "/api/v2/robot/state/map"))
    assert png[-16-len(raw):-16] == raw
    stats = status(port, "ready")
    assert stats["messages"]["count"]["received"] == 3
    assert stats["messages"]["bytes"]["received"] == 149
    first.close()
    assert status(port, "lost")["connection"]["disconnects"] == 0

    second = Broker(listener, "first/unit/")
    assert second.client == first.client
    second.connect(resumed=True)
    second.wait("StatusStateAttribute/status", b"cleaning")
    assert second.wait("MapData/map-data") == raw
    assert second.wait("MapData/map-data-hass") == png
    assert second.filters == first.filters
    stats = status(port, "ready")
    assert stats["connection"]["connects"] == 2 and stats["connection"]["reconnects"] == 1

    config = json.loads(call(port, CONFIG))
    auth = config["connection"]["authentication"]["credentials"]
    assert auth["username"] == auth["password"] == "<redacted>"
    config["customizations"]["topicPrefix"] = "second"
    config["optionalExposedCapabilities"] = ["SpeakerVolumeControlCapability"]
    call(port, CONFIG, body=config)
    second.shutdown()

    third = Broker(listener, "second/unit/")
    assert third.client == first.client
    third.connect()
    assert third.prefix + VOLUME + "/set" in third.filters
    third.command(VOLUME + "/set", "72")
    third.wait(VOLUME, b"72")
    assert json.loads(call(port, "/api/v2/robot/capabilities/SpeakerVolumeControlCapability"))["volume"] == 72
    third.command(CONTROL + "/set", "PAUSE")
    third.wait(CONTROL, b"PAUSE")
    third.wait("StatusStateAttribute/status", b"paused")
    config["enabled"] = False
    call(port, CONFIG, body=config)
    third.shutdown()
    stats = status(port, "disconnected")
    assert stats["connection"] == {"connects":3, "reconnects":1, "disconnects":2, "errors":0}, stats
    assert stats["messages"]["count"]["received"] == 5


def run(compare_original):
    with tempfile.TemporaryDirectory() as folder, socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen()
        listener.settimeout(8)
        if compare_original:
            from http_diff import original
            with original(folder) as port:
                check_original(port, listener)
            print("Passed original MQTT command, map, status discovery and counter checks")
        config = json.loads((ROOT / "backend/lib/res/default_config.json").read_text())
        config["embedded"] = False
        config["robot"]["implementation"] = "MockValetudoRobot"
        for name in ("updater", "ntpClient", "networkAdvertisement", "mqtt"):
            config[name]["enabled"] = False
        path = Path(folder) / "settings.json"
        path.write_text(json.dumps(config))
        with simulator(path) as port:
            exercise(port, listener)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--original", action="store_true", help="also exercise the original backend")
    run(parser.parse_args().original)
    print("Passed MQTT HTTP reconfiguration, recovery, discovery, commands, maps and counters")
