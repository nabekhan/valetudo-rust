"""Compare live capability responses with the original JS base classes."""
import gzip
from hashlib import sha256
import http.client
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import uuid

from smoke import ROOT, call, simulator
from vendor_smoke import TOKEN, packet, read_request

REFERENCE = Path(os.environ.get("VALETUDO_ORIGINAL", ROOT)).resolve()


ORACLE = """
const ValetudoMap = require("./backend/lib/entities/map/ValetudoMap");
const Rooms = require("./backend/lib/core/capabilities/MapSegmentationCapability");
const Restrictions = require("./backend/lib/core/capabilities/CombinedVirtualRestrictionsCapability");
async function compare() {
    const map = ValetudoMap.DESERIALIZE(JSON.parse(require("fs").readFileSync(0, "utf8")));
    const robot = {state: {map}};
    const rooms = await new Rooms({robot}).getSegments();
    const restrictions = await new Restrictions({robot}).getVirtualRestrictions();
    process.stdout.write(JSON.stringify([rooms, restrictions]));
}
compare().catch(error => {console.error(error); process.exitCode = 1;});
"""


# Decode the original upload independently of the map returned by Rust. Avoid
# the vendor transport constructor and supply the same room-mapping response.
UPLOAD_ORACLE = """
const assert = require("node:assert/strict");
const root = "./backend/lib/";
const Logger = require(root+"Logger");
Logger.warn = Logger.error = Logger.info = () => {};
require(root+"utils/Tools").IS_LOWMEM_HOST = () => false;
const model = process.argv[1];
const family = model.match(/^(Roborock|Dreame|Viomi)/)[1];
const prefix = root+"robots/"+family.toLowerCase()+"/";
const Robot = require(prefix)[model];
Object.setPrototypeOf(require(prefix+family+"ValetudoRobot"),require(root+"core/ValetudoRobot"));
const robot = new Robot({config:{get:()=>false},valetudoEventStore:{raise:()=>{}}});
let lookups = 0;
robot.sendCommand = async method => {
    assert.equal(method, "get_room_mapping");
    lookups++;
    return [[16,"Hall"],[17,"Study"]];
};
const payload = require("node:fs").readFileSync(0);
async function publish(data) {
    await robot.parseMap(await robot.preprocessMap(data));
    return robot.state.map;
}
async function run() {
    const first = await publish(payload);
    await assert.rejects(publish(Buffer.from("eAAA")));
    assert.strictEqual(robot.state.map, first);
    await assert.rejects(publish(payload.subarray(0, Math.floor(payload.length / 2))));
    assert.strictEqual(robot.state.map, first);
    const second = await publish(payload);
    assert.notEqual(first.metaData.nonce, second.metaData.nonce);
    assert.equal(lookups, family === "Roborock" ? 1 : 0);
    process.stdout.write(JSON.stringify([first,second], (_,v) =>
        ArrayBuffer.isView(v) ? Array.from(v) : v));
}
run().catch(e=>{console.error(e); process.exitCode=1;});
"""


def snapshot_digest(snapshot):
    # JSON.stringify emits integral numbers without a decimal part. Normalize
    # only those floats, leaving booleans, strings and nonintegers distinct.
    def number(raw):
        value = float(raw)
        return int(value) if value.is_integer() else value
    normalized = json.loads(json.dumps(snapshot), parse_float=number)
    return sha256(json.dumps(normalized, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def compare(model, sample, peer, settings):
    peer.bind(("127.0.0.1", 0))
    peer.settimeout(4)
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        upload = listener.getsockname()[1]
    settings.write_text(json.dumps({
        "embedded": False,
        "robot": {
            "implementation": model,
            "implementationSpecificConfig": {
                "deviceId": 9, "localSecret": TOKEN.hex(), "cloudSecret": "2a" * 16,
                "localPort": peer.getsockname()[1], "cloudPort": 0, "uploadPort": upload,
            },
        },
    }))
    with simulator(settings) as port:
        hello, endpoint = peer.recvfrom(64)
        assert hello == bytes.fromhex("21310020" + "ff" * 28)
        peer.sendto(packet(), endpoint)
        binary = (REFERENCE / "backend/test/lib/robots" / sample).read_bytes()
        roborock = model.startswith("Roborock")
        payload = gzip.compress(binary) if roborock else binary

        def upload_map(content, lookup=False):
            conn = http.client.HTTPConnection("127.0.0.1", upload, timeout=6)
            try:
                conn.request("PUT", "/api/miio/fds_upload_handler/map.bin", content)
                if lookup:
                    query = read_request(peer, endpoint)
                    assert query["method"] == "get_room_mapping" and query["params"] == []
                    peer.sendto(packet({"id": query["id"], "result": [[16, "Hall"], [17, "Study"]]}),
                                endpoint)
                reply = conn.getresponse()
                assert reply.status == 200 and reply.read() == b"OK"
            finally:
                conn.close()
            return call(port, "/api/v2/robot/state/map")

        reference = json.loads(subprocess.run(
            ["node", "-e", UPLOAD_ORACLE, model], input=payload, cwd=REFERENCE,
            check=True, stdout=subprocess.PIPE, timeout=10,
        ).stdout)
        first = upload_map(payload, lookup=roborock)
        assert json.loads(upload_map(b"eAAA")) == json.loads(first)
        truncated = payload[:len(payload)//2]
        assert json.loads(upload_map(truncated)) == json.loads(first)
        data = upload_map(payload)
        assert len(reference) == 2
        nonces = set()
        trace = {"original": [], "rust": []}
        for actual_map, original_map in zip([json.loads(first), json.loads(data)], reference):
            for m in (actual_map, original_map):
                nonce = uuid.UUID(m["metaData"].pop("nonce"))
                assert nonce.version == 4
                nonces.add(nonce)
            for side, snapshot in (("original",original_map),("rust",actual_map)):
                trace[side].append(snapshot_digest(snapshot))
            assert trace["original"][-1] == trace["rust"][-1]
            for key in set(actual_map) | set(original_map):
                assert actual_map[key] == original_map[key], (model, key)
        assert len(nonces) == 4
        expected = json.loads(subprocess.run(
            ["node", "-e", ORACLE], input=data, cwd=REFERENCE, check=True,
            stdout=subprocess.PIPE, timeout=10,
        ).stdout)
        assert expected[0], "Expected a nonempty test map"
        assert len(expected) == 2
        for cap, value in zip(("MapSegmentationCapability", "CombinedVirtualRestrictionsCapability"),
                              expected):
            actual = json.loads(call(port, "/api/v2/robot/capabilities/" + cap))
            assert actual == value, (model, cap, actual, value)
        print(f"Passed {model} upload, failure recovery, rooms and restrictions for {len(expected[0])} rooms")

        return {"sample":sample,"bytes":len(payload),"truncatedBytes":len(truncated),
                "commands":["upload","malformed","half-frame","upload","rooms","restrictions"],
                "rooms":len(expected[0]),"snapshots":trace}


if __name__ == "__main__":
    for implementation, fixture in [
        ("RoborockS7ValetudoRobot",
         "roborock/res/map/S6_FW2652_with_active_segment_and_no_mop_zone.bin"),
        ("DreameD9ValetudoRobot", "dreame/res/map/z10_1056_virtual_restrictions.bin"),
        ("ViomiV8ValetudoRobot", "3irobotix/res/map/converted_3790.bin"),
    ]:
        with tempfile.TemporaryDirectory() as folder, socket.socket(
            socket.AF_INET, socket.SOCK_DGRAM
        ) as firmware:
            compare(implementation, fixture, firmware, Path(folder) / "settings.json")
