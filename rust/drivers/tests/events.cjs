// Offline comparison only. No robot, socket or service is constructed.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const robots = require("../../../backend/lib/robots");
const Dummycloud = require("../../../backend/lib/miio/Dummycloud");

const cases = [];
function record(model, method, params = []) {
    const msg = {id: cases.length + 100, method, params};
    const events = [];
    let reply = null;
    const capture = async value => {
        assert.equal(reply, null);
        reply = value;
    };
    const robot = Object.create(robots[model].prototype, {
        sendCloud: {value: capture},
        parseAndUpdateState: {value: value => events.push(["state", value])},
        preprocessAndParseMap: {value: async value => events.push(["map", value])},
        pollMap: {value: () => events.push(["pollMap"])},
        pollState: {value: async () => events.push(["pollState"])},
        valetudoEventStore: {value: {raise: e => events.push([e.constructor.name])}}
    });
    if (method.startsWith("_otc.") || method === "_async.stat") {
        Dummycloud.prototype.handleIncomingCloudMessage.call({
            spoofedIP:"127.0.0.1", miioSocket:{sendMessage:capture}
        }, msg);
    } else if (!robot.onIncomingCloudMessage(msg)) {
        events.push(["unknown", msg]);
    }
    cases.push({model, msg, events, reply});
}
const rr = "RoborockS7ValetudoRobot";
const dr = "DreameD9ValetudoRobot";
const vi = "ViomiV8ValetudoRobot";
for (const model of Object.keys(robots).sort()) {
    if (model.startsWith("Roborock")) {
        record(model, "properties_changed", [{siid:2, piid:1, value:5}]);
    } else if (model.startsWith("Dreame")) {
        record(model, "properties_changed", [
            {siid:6, piid:1, value:"frame"},
            {siid:4, piid:2, value:2},
            {siid:18, piid:1, value:1},
            {siid:1, piid:3, value:0}
        ]);
    } else if (model.startsWith("Viomi")) {
        record(model, "prop.battary_life", [77]);
    }
}
for (const method of ["_otc.info", "_otc.ncinfo", "_otc.ncstat", "_async.stat",
    "event.bin_full", "event.remind_to_save_map", "event.segment_map_done",
    "event.back_to_origin_fail", "event.clean_complete", "_sync.getctrycode",
    "_sync.getAppData", "event.unknown"]) record(rr, method);
record(rr, "props", {state: 3});
record(rr, "event.status", [{battery: 40}]);
record(rr, "event.status", [{state: 5, battery: 40}]);
record(rr, "event_occured", {siid:2, arguments:[{piid:2,value:7},{piid:3,value:105}]});
record(rr, "properties_changed", [
    {siid:8,piid:3,value:9}, {siid:3,piid:1,value:55}, {siid:2,piid:2,value:0}
]);
for (const model of [dr, "Dreame1CValetudoRobot"]) {
    record(model, "event_occured", {siid:18, arguments:[{piid:6,value:1}]});
    record(model, "props", {ota_state:0});
    record(model, "props", {ota_state:"busy"});
    record(model, "dev_auth");
}
for (const method of ["vendor_lic", "ali_lic", "lwt", "ai_file_upload", "_sync.update_vacuum_mapinfo"]) {
    record(dr, method);
}
record(vi, "props", {ota_state:0});
record(vi, "event.finish");
record(vi, "props", {state:5});

const file = path.join(__dirname, "events.json");
if (process.argv.includes("--burst")) {
    const burst = cases.length;
    record(rr, "properties_changed", Array.from({length: 150}, (_, i) =>
        ({siid:3, piid:1, value:i % 101})));
    record(dr, "properties_changed", Array.from({length: 150}, (_, i) =>
        i === 139 ? {siid:6, piid:1, value:"late frame"} : {siid:4, piid:1, value:i % 30}));
    process.stdout.write(JSON.stringify(cases.slice(burst)));
} else if (process.argv.includes("--check")) {
    assert.deepEqual(JSON.parse(fs.readFileSync(file)), cases);
    console.log(cases.length + " upstream event cases matched");
} else {
    process.stdout.write("[\n" + cases.map(c => JSON.stringify(c)).join(",\n") + "\n]\n");
}
