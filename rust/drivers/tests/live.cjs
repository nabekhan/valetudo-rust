// Characterization tests for the state and capability errors exercised by
// session/live.rs. Load the original classes with the network constructor
// bypassed, just as in roborock.cjs. No file access or firmware is required.
const assert = require("node:assert/strict");
const test = require("node:test");
const robots = require("../../../backend/lib/robots");
const Roborock = require("../../../backend/lib/robots/roborock/RoborockValetudoRobot");
const Base = require("../../../backend/lib/core/ValetudoRobot");
const Router = require("../../../backend/lib/webserver/RobotRouter");
const FirmwareError = require("../../../backend/lib/miio/MiioErrorResponseRobotFirmwareError");
Object.setPrototypeOf(Roborock, Base);

function createRobot() {
    return new robots.RoborockS7ValetudoRobot({config: {get: () => false}});
}

test("preserves the battery when a custom fan preset throws before publication", () => {
    const robot = createRobot();
    let published = false;
    robot.onStateAttributesUpdated(() => { published = true; });
    assert.throws(() => robot.parseAndUpdateState({battery: 27, fan_power: 0}),
        /Missing custom value for CUSTOM preset/);
    assert.equal(published, false);
    assert.equal(robot.state.attributes.find(a => a.__class === "BatteryStateAttribute").level, 27);
});

test("polls both state routes, serves the cached map and distinguishes firmware errors", async () => {
    const robot = createRobot();
    const calls = [];
    robot.sendCommand = async method => {
        calls.push(method);
        throw new FirmwareError("busy", {code: -2, message: "busy"});
    };
    const router = new Router({robot, validator: (req, res, next) => next()});
    function request(method, url, body) {
        return new Promise((resolve, reject) => {
            const res = {
                code: 200,
                status(code) { this.code = code; return this; },
                json(value) { resolve([this.code, value]); },
                send(value) { resolve([this.code, value]); }
            };
            router.getRouter()({method, url, path: url, body}, res, reject);
        });
    }
    try {
        assert.deepEqual(await request("GET", "/state/map"), [200, robot.state.map]);
        for (const path of ["/state", "/state/attributes"]) {
            assert.deepEqual(await request("GET", path), [500, "MiioErrorResponseRobotFirmwareError: busy"]);
        }
        assert.deepEqual(await request("PUT", "/capabilities/BasicControlCapability", {action: "pause"}),
            [500, "busy"]);
        assert.deepEqual(calls, ["get_status", "get_status", "app_pause"]);
    } finally {
        router.shutdown();
        await Base.prototype.shutdown.call(robot);
    }
});
