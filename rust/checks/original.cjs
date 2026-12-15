// Start a new simulator for each recording. Never read the machine's Valetudo config.
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "valetudo-oracle-"));
process.env.VALETUDO_CONFIG_PATH = path.join(tmp, "config.json");
process.env.VALETUDO_LOG_PATH = path.join(tmp, "server.log");
process.env.VALETUDO_HUMAN_READABLE_SYSTEM_ID = "valetudo-mock";
const settings = require("../../backend/lib/res/default_config.json");
settings.embedded = false;
settings.robot.implementation = "MockValetudoRobot";
settings.webserver.port = Number(process.env.PORT || 39160);
if (process.argv.includes("--timer-fixture")) {
  settings.timers = JSON.parse(fs.readFileSync(path.join(tmp, "..", "timers.json"), "utf8"));
}
for (const name of ["ntpClient","networkAdvertisement","updater","mqtt"]) settings[name].enabled = false;
fs.writeFileSync(process.env.VALETUDO_CONFIG_PATH, JSON.stringify(settings));
process.on("exit", () => fs.rmSync(tmp,{recursive:true,force:true}));
// Restrict test traffic to loopback, including on a shared development machine.
const http = require("node:http");
const listen = http.Server.prototype.listen;
http.Server.prototype.listen = function (port, callback) {
  return listen.call(this, port, "127.0.0.1", callback);
};
// Express sendFile treats a hidden worktree ancestor as part of the URL
// when called with an absolute path. Keep its dotfile policy intact and
// scope these two known generated fixture paths to their own directories.
const express = require("express");
const sendFile = express.response.sendFile;
const fixtures = new Set([
  process.env.VALETUDO_LOG_PATH,
  path.resolve(__dirname,"../../backend/lib/webserver/middlewares/res/egg_term.html")
]);
express.response.sendFile = function (file, ...args) {
  if (fixtures.has(file) && !args.length && path.dirname(file).split(path.sep).some(p=>p.startsWith("."))) {
    return sendFile.call(this, path.basename(file), {root:path.dirname(file)});
  }
  return sendFile.call(this,file,...args);
};
// Supply the same deterministic input to the simulator's random Wi-Fi readings.
Math.random = () => 0.5;
if (process.argv.includes("--dispatch-trace")) {
  const record = (name, methods) => {
    const proto = require("../../backend/lib/robots/mock/capabilities/" + name).prototype;
    for (const method of methods) {
      const invoke = proto[method];
      proto[method] = function (...args) {
        const result = invoke.apply(this, args);
        const label = method === "selectPreset" ? args[0] : method;
        fs.appendFileSync(path.join(tmp, "..", "original.log"), "DISPATCH " + label + "\n");
        return result;
      };
    }
  };
  record("MockBasicControlCapability", ["start", "stop", "home", "pause"]);
  record("MockFanSpeedControlCapability", ["selectPreset"]);
}
if (process.argv.includes("--stream-fixture")) {
  const Tools = require("../../backend/lib/utils/Tools");
  const LinuxTools = require("../../backend/lib/utils/LinuxTools");
  Tools.GET_NETWORK_INTERFACE_MACS_FROM_NODEJS = LinuxTools.GET_NETWORK_INTERFACE_MACS = () => ["valetudo-mock"];
  // MockFanSpeedControlCapability mutates the state without notifying.
  // Inject the separate device notification to test the SSE listener.
  const fan = require("../../backend/lib/robots/mock/capabilities/MockFanSpeedControlCapability").prototype;
  const select = fan.selectPreset;
  fan.selectPreset = async function (preset) {
    await select.call(this, preset);
    this.robot.emitStateAttributesUpdated();
  };
}
if (process.argv.includes("--media")) {
  // Only substitute host effects. The original webserver, capability checks,
  // rate limiters and config store still handle every request.
  const Mock = require("../../backend/lib/robots/mock/MockValetudoRobot");
  const Camera = require("../../backend/lib/core/capabilities/DuststreamingCapability");
  const Images = require("../../backend/lib/core/capabilities/ObstacleImagesCapability");
  const buildMap = Mock.prototype.buildMap;
  Mock.prototype.buildMap = function () {
    buildMap.call(this);
    if (this.capabilities[Camera.TYPE]) return;
    const camera = new Camera({robot:this,dimensions:{width:640,height:480}});
    let installed = false;
    camera.isDuststreamerInstalled = () => installed;
    camera.selfDestruct = async () => { installed = false; };
    this.registerCapability(camera);
    this.registerCapability(new Images({robot:this,fileFormat:"jpg",dimensions:{width:672,height:504}}));
  };
}
if (process.argv.includes("--shutdown-trace")) {
  const assert = require("node:assert/strict");
  const trace = [];
  // Keep original implementations. Observe successful teardown and actual
  // cleanup of the scheduler and all four subscription sets.
  for (const name of ["scheduler/Scheduler", "webserver/RobotRouter", "webserver/ValetudoRouter"]) {
    const proto = require("../../backend/lib/" + name).prototype;
    const shutdown = proto.shutdown;
    proto.shutdown = function (...args) {
      const timer = this.timerEvaluationInterval;
      if (timer) assert.equal(timer._destroyed, false);
      const result = shutdown.apply(this,args);
      if (name === "scheduler/Scheduler") assert.equal(timer._destroyed, true);
      else for (const hub of Object.values(this.sseHubs)) assert.equal(hub.clients.size, 0);
      trace.push(name);
      return result;
    };
  }
  process.on("exit",code => {
    fs.writeFileSync(path.join(tmp,"..","shutdown.json"),JSON.stringify({code,trace}));
  });
}
require("../../backend/index.js");
