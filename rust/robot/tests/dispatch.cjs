// Capture actual Express routing, entity construction and result wrapping.
// No firmware, sockets or host providers are needed at this boundary.
const fs = require("node:fs");
const assert = require("node:assert/strict");
const base = __dirname + "/../../../backend/lib/webserver";
const Router = require(base + "/CapabilitiesRouter");
const names = [...new Set(require("../src/profiles.json").catalog.map(c => c.name))].sort();
const methods = new Set();
for (const file of fs.readdirSync(base + "/capabilityRouters").filter(f => f.endsWith("Router.js"))) {
    const code = fs.readFileSync(base + "/capabilityRouters/" + file, "utf8");
    for (const match of code.matchAll(/this\.capability\.(\w+)\(/g)) methods.add(match[1]);
}
let calls;
const capabilities = names.map(name => {
    const recorder = {getType: () => name};
    for (const method of methods) {
        recorder[method] = (...args) => {
            calls.push([method, args]);
            return method;
        };
    }
    return recorder;
});
const router = new Router({robot: {capabilities}, validator: (req, res, next) => next()}).getRouter();
const points = {pA:{x:10,y:20},pB:{x:30,y:20},pC:{x:30,y:40},pD:{x:10,y:40}};
const puts = require("./commands.json").map(({url, body}) => [url.slice("/capabilities/".length), body]);
puts.push(
    ["ConsumableMonitoringCapability/filter", {action:"reset"}],
    ["HighResolutionManualControlCapability", {action:"move",vector:{angle:30,velocity:-0.5}}],
    ["MapSegmentationCapability", {action:"start_segment_action",segment_ids:["5","4"],customOrder:true,iterations:2}],
    ["MapSegmentEditCapability", {action:"join_segments",segment_a_id:"2",segment_b_id:"4"}],
    ["MapSegmentEditCapability", {action:"split_segment",segment_id:"2", pA:points.pA,pB:points.pC}],
    ["MapSegmentRenameCapability", {action:"rename_segment",segment_id:"3",name:"Office"}],
    ["MapSegmentMaterialControlCapability", {action:"set_material",segment_id:"2",material:"wood"}],
    ["MapSnapshotCapability", {action:"restore",id:"7"}],
    ["MapAnnotationsCapability", [{type:"threshold",points:[points.pA,points.pB]}]],
    ["CombinedVirtualRestrictionsCapability", {virtualWalls:[{points}],restrictedZones:[{points,type:"mop"}]}],
    ["QuirksCapability", {id:"test",value:"on"}],
    ["AutoEmptyDockAutoEmptyDurationControlCapability", {duration:"short"}],
    ["MopDockMopDryingTimeControlCapability", {duration:3}],
    ["MopDockMopWashTemperatureControlCapability", {temperature:"hot"}],
    ["CleanRouteControlCapability", {route:"deep"}],
    ["BasicControlCapability", {action:"invalid"}],
    ["MapSegmentEditCapability", {action:"split_segment"}],
    ["SpeakerVolumeControlCapability", {action:"set_volume",value:"no"}],
    ["FanSpeedControlCapability/preset", {}]
);
for (const name of names.filter(n=>/ControlCapability$|KeyLockCapability|ObstacleImagesCapability/.test(n))) {
    if (!/^(Basic|FanSpeed|WaterUsage|OperationMode|SpeakerVolume|CarpetSensorMode|MapSegmentMaterial|CleanRoute|MopDockMopWashTemperature|MopDockMopDryingTime|AutoEmptyDockAutoEmpty)/.test(name)) {
        for (const action of ["enable","disable"]) puts.push([name,{action}]);
    }
}
// Object-key lookup accepts singleton arrays. Strict equality does not.
for (const cap of ["BasicControlCapability", "MopDockCleanManualTriggerCapability", "MopDockDryManualTriggerCapability"]) {
    for (const action of [["start"], [["stop"]], ["start", "stop"], []]) puts.push([cap, {action}]);
}
puts.push(["MappingPassCapability", {action:["start_mapping"]}]);
async function record(method, path, body) {
    calls = [];
    const result = await new Promise((resolve,reject) => {
        const res = {
            code:200,
            status(code) { this.code=code; return this; },
            sendStatus:code=>resolve([code,null]),
            json(value) { resolve([this.code,value]); }
        };
        router({url:"/"+path,method,body},res,err=>err ? reject(err) : resolve(null));
    });
    const [name, ...resource] = path.split("/");
    return {method,name,resource:resource.join("/"),body,result,calls};
}
(async () => {
    const vectors = [];
    for (const name of names) {
        for (const suffix of ["","/properties","/presets"]) vectors.push(await record("GET",name+suffix,null));
    }
    for (const [path,body] of puts) vectors.push(await record("PUT",path,body));
    const file = __dirname+"/dispatch.json";
    const data = vectors.map(v=>JSON.stringify(v)).join(",\n");
    const output = "[\n"+data+"\n]\n";
    if (process.argv.includes("--check")) assert.equal(fs.readFileSync(file,"utf8"),output);
    else fs.writeFileSync(file,output);
    console.log(vectors.length, "routes across", names.length, "capabilities");
})().catch(err=>{ console.error(err); process.exitCode=1; });
