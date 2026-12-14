// Only the clock, config and robot are fixtures. Use the original evaluator,
// timer actions and preset classes. Each job has its own capability trace.
const {readFileSync} = require("node:fs");
const Logger = require("../../../backend/lib/Logger");
const Tools = require("../../../backend/lib/utils/Tools");
const Synced = require("../../../backend/lib/entities/core/ntpClient/ValetudoNTPClientSyncedState");
Logger.info = Logger.debug = Logger.warn = () => {};
const assert = require("node:assert/strict");
require("../../../backend/lib/utils/misc").sleep = async ms => assert.equal(ms, 5000);
const Scheduler = require("../../../backend/lib/scheduler/Scheduler");
const NativeDate = Date;
let now;
global.Date = class extends NativeDate {
    constructor(...args) { super(...(args.length ? args : [now])); }
};
function robotFor(trace) {
    const capabilities = {};
    const record = (name, body) => trace.push(["/api/v2/robot/capabilities/" + name, body]);
    capabilities.BasicControlCapability = {start: () => record("BasicControlCapability", {action:"start"})};
    capabilities.MapSegmentationCapability = {
        executeSegmentAction: (segments, options) => record("MapSegmentationCapability", {
            action:"start_segment_action", segment_ids:segments.map(s => s.id), ...options
        })
    };
    for (const name of ["FanSpeedControlCapability","WaterUsageControlCapability","OperationModeControlCapability"]) {
        capabilities[name] = {selectPreset: value => record(name + "/preset", {name:value})};
    }
    return {capabilities, hasCapability: name => Object.hasOwn(capabilities, name)};
}
async function run({timers, steps}) {
    const ntpClient = {};
    const settings = {timers};
    const scheduler = new Scheduler({config:{get: key => settings[key]}, ntpClient});
    const observations = [];
    const pending = [];
    scheduler.executeTimer = async timer => {
        const trace = [];
        pending.push(Scheduler.prototype.executeTimer.call({robot:robotFor(trace)}, timer).then(() => trace));
    };
    try {
        for (const step of steps) {
            now = step.now;
            settings.embedded = step.embedded;
            Tools.GET_BUILD_TIMESTAMP = () => new Date(step.build ?? -1);
            ntpClient.state = step.synced ? new Synced({offset:0}) : null;
            scheduler.evaluateTimers();
            observations.push((await Promise.all(pending.splice(0))).filter(trace => trace.length));
        }
    } finally {
        await scheduler.shutdown();
    }
    console.log(JSON.stringify(observations));
}
run(JSON.parse(readFileSync(0, "utf8"))).catch(e => {console.error(e); process.exitCode = 1;});
