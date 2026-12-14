// Exercise the original controller, including MQTT.js, over a disposable socket.
// This is an independent upstream check. The native binary never invokes Node.
const assert = require("node:assert/strict");
const net = require("node:net");
const zlib = require("node:zlib");
const packets = require("mqtt-packet");
const backend = require("node:module").createRequire(require("node:path").resolve(__dirname, "../../../backend/lib/index.js"));
const Robot = backend("./robots/mock/MockValetudoRobot");
const Controller = backend("./mqtt/MqttController");
const Events = backend("./ValetudoEventStore");
backend("./utils/Tools").GET_HUMAN_READABLE_SYSTEM_ID = () => "system";

const base = "lab/unit/";
const denied = base + "BasicControlCapability/operation/set";
const allowed = base + "hass/unit_vacuum/command";
const states = [];
const filters = new Set();
const removed = new Set();
const maps = new Map();
let count = 0;
let bytes = 0;
let disconnect = false;
const server = net.createServer(socket => {
    socket.setNoDelay(true);
    const parser = packets.parser();
    socket.on("data", data => parser.parse(data));
    const reply = packet => socket.write(packets.generate(packet));
    parser.on("packet", packet => {
        const {messageId, topic, payload} = packet;
        switch (packet.cmd) {
            case "connect":
                assert.equal(packet.clientId, "valetudo_system");
                assert.equal(packet.clean, false);
                assert.equal(packet.will.topic, base + "$state");
                assert.equal(packet.will.payload.toString(), "lost");
                reply({cmd:"connack", returnCode:0});
                break;
            case "subscribe": {
                const granted = packet.subscriptions.map(sub => {
                    filters.add(sub.topic);
                    return sub.topic === denied ? 128 : sub.qos;
                });
                reply({cmd:"suback", messageId, granted});
                break;
            }
            case "publish":
                ++count;
                if ([base+"MapData/map-data", base+"MapData/map-data-hass"].includes(topic)) {
                    assert.equal(packet.qos, 1);
                    assert(packet.retain);
                    maps.set(topic, payload);
                    bytes += payload.length;
                } else {
                    bytes += payload.toString().length;
                }
                if (topic === base + "$state") {
                    assert.equal(packet.qos, 0);
                    assert(packet.retain);
                    states.push(payload.toString());
                }
                if (packet.qos === 1) reply({cmd:"puback", messageId});
                break;
            case "unsubscribe":
                packet.unsubscriptions.forEach(t => removed.add(t));
                reply({cmd:"unsuback", messageId});
                break;
            case "disconnect":
                disconnect = true;
                break;
            default:
                assert.fail(packet.cmd);
        }
    });
});

const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
const run = async () => {
    await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
    const mqtt = structuredClone(backend("./res/default_config.json").mqtt);
    mqtt.enabled = true;
    mqtt.identity.identifier = "unit";
    mqtt.customizations.topicPrefix = "lab";
    Object.assign(mqtt.connection, {host:"127.0.0.1", port:server.address().port});
    const config = {get: key => key === "mqtt" ? mqtt : key === "debug" ? {} : false, onUpdate() {}};
    const valetudoEventStore = new Events({});
    const robot = new Robot({config, valetudoEventStore});
    const controller = new Controller({config, robot, valetudoEventStore, valetudoHelper:{
        getFriendlyName:() => "Robot 🧹", onFriendlyNameChanged() {}
    }});
    for (const attr of robot.state.attributes) {
        robot.state.upsertFirstMatchingAttribute(attr);
    }
    while (maps.size < 2 || controller.getStatus().state !== "ready") await delay(10);
    const raw = maps.get(base + "MapData/map-data");
    const png = maps.get(base + "MapData/map-data-hass");
    assert.deepEqual(JSON.parse(zlib.inflateSync(raw)), JSON.parse(JSON.stringify(robot.state.map)));
    assert.deepEqual(png.subarray(-16-raw.length, -16), raw);
    assert(filters.has(denied) && filters.has(allowed));
    assert(!Object.hasOwn(controller.subscriptions, denied));
    assert(Object.hasOwn(controller.subscriptions, allowed));
    await controller.shutdown();
    while (!disconnect) await delay(10);
    assert.deepEqual(states.slice(-4), ["init","disconnected","lost","disconnected"]);
    assert(!removed.has(denied) && removed.has(allowed));
    const stats = controller.getStatus().stats;
    assert.equal(stats.messages.count.sent, count);
    assert.equal(stats.messages.bytes.sent, bytes);
    assert.equal(stats.connection.errors, 0);
    console.log({states, requested:filters.size, removed:removed.size, stats});
    server.close();
};
setTimeout(() => { throw new Error("original broker scenario timed out"); }, 15000);
run().then(() => process.exit(0), err => { console.error(err); process.exit(1); });
