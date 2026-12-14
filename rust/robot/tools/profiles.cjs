// Development only. Extract model declarations from the upstream JS classes.
// Replace transports before loading the concrete robot classes. No startup,
// polling, credential reads, command execution or device operations.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const {createRequire} = require("node:module");
const backend = createRequire(path.resolve(__dirname, "../../../backend/lib/index.js"));
const Base = backend("./core/ValetudoRobot");
const Miio = backend("./robots/MiioValetudoRobot");
const EventStore = backend("./ValetudoEventStore");
const forge = backend("node-forge");
function offline(module, replacement) {
    const id = backend.resolve(module);
    require.cache[id] = {id, filename:id, loaded:true, exports:replacement};
}
offline("./robots/MiioValetudoRobot", class extends Base {
    static READ_DEVICE_CONF = Miio.READ_DEVICE_CONF;
});
offline("./msmart/MSmartDummycloud", class {});
offline("./utils/DummyCloudTLSManager", class {});
const robots = backend("./robots");
const factory = backend("./core/ValetudoRobotFactory");
const out = path.resolve(__dirname,"../src/profiles.json");
const originalRead = fs.readFileSync;
const files = new Map();
fs.existsSync = name => files.has(name);
fs.readFileSync = name => {
    if (!files.has(name)) throw new Error("No fixture for "+name);
    return Buffer.from(files.get(name));
};
forge.pki.privateKeyFromPem = forge.pki.certificateFromPem = () => ({});
const networkDisabled = () => { throw Error("Unexpected transport use"); };
require("node:net").Server.prototype.listen = networkDisabled;
require("node:net").Socket.prototype.connect = networkDisabled;
require("node:dgram").createSocket = networkDisabled;

const paths = {
    Roborock:"/mnt/default/device.conf",
    Viomi:"/etc/miio/device.conf",
    Dreame:"/data/config/miio/device.conf",
    Midea:"/oem/midea/device.sn8"
};
const backport = "/etc/dustbuilder_backport";
const reserve = "/mnt/reserve/device.conf";
function detect(implementation, Robot) {
    if (implementation === "MockValetudoRobot") return {ids:[]};
    const family = Object.keys(paths).find(k => implementation.startsWith(k));
    const file = paths[family];
    const handler = Robot.IMPLEMENTATION_AUTO_DETECTION_HANDLER;
    const ids = [...handler.toString().matchAll(/"([a-z0-9]+\.vacuum\.[a-z0-9]+|750Y[A-Z0-9]+)"/g)].map(m=>m[1]);
    assert(ids.length, implementation);
    const matches = {};
    for (const id of ids) {
        files.clear();
        const data = family==="Midea" ? id+"\n" : "did=1\nkey=test\nmodel="+id+"\n";
        files.set(file,data);
        const ordinary = handler();
        files.set(backport,"");
        const special = handler();
        assert(ordinary || special, id);
        if (ordinary!==special) matches.backport = special;
        if (ordinary) files.delete(backport);
        assert.equal(factory.autodetectRobotImplementation(), Robot, id);
        files.set(reserve,"");
        if (!handler()) {
            files.set(reserve,data);
            assert(handler());
            matches.reserve = true;
        }
    }
    return {file, ids,...matches};
}
const catalog = [];
function capabilities(robot) {
    return Object.values(robot.capabilities).map(cap=>{
        const entry = {name:cap.getType(), driver:cap.constructor.name, properties:cap.getProperties()};
        if (cap.getPresets) {
            entry.presets = cap.getPresets();
            entry.values = cap.presets.map(p=>p.value);
        }
        if (cap.quirks) entry.quirks = cap.quirks.map(({id,title,description,options})=>({id,title,description,options}));
        const serialized = JSON.stringify(entry);
        const index = catalog.indexOf(serialized);
        return index===-1 ? catalog.push(serialized)-1 : index;
    });
}
function firmware(robot,family) {
    if (family === "Mock") return "mock";
    const source = robot.getFirmwareVersion.toString();
    const format = source.includes("/etc/rr-info") ? "rrInfo" : family.toLowerCase();
    const [filename,data,expected] = {
        rrInfo:["/etc/rr-info","Version:01.02_0304\n","01.02_0304"],
        roborock:["/etc/os-release","ROBOROCK_VERSION=01.02_0304\n","0304"],
        viomi:["/etc/YMsave01/os-release","VIOMI_VERSION=01.02_0304\n","0304"],
        dreame:["/etc/os-release",'{"fw_arm_ver":"01.02_0304"}',"0304"],
        midea:["/etc/version.conf","device_01.02_0304\n","0304"]
    }[format];
    files.set(filename,data);
    assert.deepEqual(robot.getProperties(),{firmwareVersion:expected});
    return format;
}
function describe(implementation, Robot) {
    const detection = detect(implementation,Robot);
    files.clear();
    files.set("/etc/ssl/valetudo/ca.key","");
    files.set("/etc/ssl/valetudo/ca.pem","");
    const construct = embedded => new Robot({
        config:{get:key=>key==="embedded" ? embedded : {}},
        valetudoEventStore:new EventStore({})
    });
    const robot = construct(false);
    const embedded = construct(true);
    assert.equal(robot.constructor.name,implementation);
    assert.equal(embedded.getModelName(),robot.getModelName());
    assert.deepEqual(embedded.getModelDetails(),robot.getModelDetails());
    return {
        implementation,
        manufacturer:robot.getManufacturer(),
        modelName:robot.getModelName(),
        modelDetails:robot.getModelDetails(),
        detection,
        firmware:firmware(embedded,implementation.match(/^[A-Z][a-z]+/)[0]),
        standalone:capabilities(robot),
        embedded:capabilities(embedded)
    };
}
if (require.main !== module) {
    files.set("/etc/ssl/valetudo/ca.key","");
    files.set("/etc/ssl/valetudo/ca.pem","");
    module.exports = {robots, backend, EventStore};
} else {
    const models = Object.entries(robots).map(([name,Robot])=>describe(name,Robot));
    const payload = JSON.stringify({catalog:catalog.map(v=>JSON.parse(v)),models},null,2)+"\n";
    if (process.argv.includes("--check")) {
        assert.equal(payload,originalRead(out,"utf8"),"Profile data changed. Regenerate and inspect the changes.");
    } else {
        fs.writeFileSync(out,payload);
    }
    console.log(models.length,"models",catalog.length,"distinct capability profiles");
    process.exit(0);
}
