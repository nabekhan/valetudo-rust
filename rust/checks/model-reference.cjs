// Run from a disposable copy next to profiles.cjs. Intercept Linux providers
// before upstream modules capture child_process functions at import time.
const fs = require("node:fs");
const {EventEmitter} = require("node:events");
const assert = require("node:assert/strict");
const child = require("node:child_process");
const requests = JSON.parse(fs.readFileSync("requests.json"));
const maps = Object.fromEntries(["roborock","viomi","dreame"].map(v=>[v,fs.readFileSync(v+".bin")]));
const midea = JSON.parse(fs.readFileSync("midea.json"));
const save = fs.writeFileSync;
let host=[];
const forbidden = () => { throw Error("unexpected host operation"); };
for (const key of ["exec", "execSync", "execFile", "execFileSync", "fork"]) child[key] = forbidden;
child.exec = (command,callback) => {
    assert.equal(command,"mp3aplay /oem/sound/2.mp3");
    host.push("speaker");
    callback(null,"","");
};
child.spawnSync = (tool,args) => {
    assert.equal(tool,"iw");
    assert.equal(args.at(-1),"link");
    host.push("link");
    return {stdout:Buffer.from("Not connected.\n")};
};
child.spawn = (tool,args) => {
    assert.equal(tool,"iw");
    assert.equal(args.at(-1),"scan");
    host.push("scan");
    const scan = new EventEmitter();
    scan.stdout = new EventEmitter();
    scan.stderr = new EventEmitter();
    queueMicrotask(()=>scan.emit("close",0));
    return scan;
};
const {PresetSelectionCapability, ValetudoBasedCapability} = require("../../../backend/lib/core/capabilities");
const Router = require("../../../backend/lib/webserver/CapabilitiesRouter");
// Observe the exact prototype that initialized the requested capability.
// A base properties registration alone does not exercise an abstract method.
const mounted=new WeakMap();
const handlers=require("../../../backend/lib/webserver/capabilityRouters");
const base=require("../../../backend/lib/webserver/capabilityRouters/CapabilityRouter");
for (const [file,handler] of Object.entries({...handlers,CapabilityRouter:base})) {
    for (const method of ["preInit","initRoutes"]) {
        if(!Object.hasOwn(handler.prototype,method))continue;
        const invoke=handler.prototype[method];
        handler.prototype[method]=function(...args){
            const result=invoke.apply(this,args);
            if(!mounted.has(this.capability))mounted.set(this.capability,[]);
            mounted.get(this.capability).push([file,method]);
            return result;
        };
    }
}
const Packet = require("../../../backend/lib/msmart/MSmartPacket");
const logger = require("../../../backend/lib/Logger");
logger.warn = logger.info = logger.error = () => {};
require("../../../backend/lib/utils/misc").sleep = async () => {};
const {robots,backend,EventStore} = require("./profiles.cjs");
// Only an in-memory Midea document may be replaced. No fixture performs
// device filesystem operations, even for the atomic rename sequence.
const roomPath="/oem/slam/room_cfg02.settings";
const readFixture=fs.readFileSync;
let rooms, pending;
fs.statSync = path=>{
    if (path===roomPath && rooms) return {uid:1,gid:2,mode:384,mtimeMs:1};
    throw Error("missing fixture");
};
fs.readFileSync = path=>path===roomPath && rooms?Buffer.from(JSON.stringify(rooms)):readFixture(path);
fs.writeFileSync = (path,data)=>{
    assert.equal(path,roomPath+".tmp");
    assert(rooms);
    pending=JSON.parse(data);
};
fs.chownSync = (path,uid,gid)=>assert.deepEqual([path,uid,gid],[roomPath+".tmp",1,2]);
fs.chmodSync = (path,mode)=>assert.deepEqual([path,mode],[roomPath+".tmp",384]);
fs.renameSync = (from,to)=>{
    assert.deepEqual([from,to],[roomPath+".tmp",roomPath]);
    host.push(pending);
    rooms=pending;
    pending=undefined;
};
fs.unlinkSync = forbidden;
process.setMaxListeners(0);
const copy = obj => JSON.parse(JSON.stringify(obj));

function miio(method, params) {
    switch (method) {
        case "miIO.info": return {ap:{bssid:""}};
        case "get_room_mapping": return [[1,"Kitchen"],[2,"Hall"]];
        case "get_status": return [{clean_time:47,clean_area:12250,map_status:23,lab_status:3}];
        case "get_clean_summary": return [120,24000,1,[]];
        case "get_carpet_mode": return [{enable:0,stall_time:311,current_low:2,current_high:7,current_integral:100}];
        case "get_prop": return params.map(k=>({s_time:34,s_area:12,remember_map:0,box_type:3}[k]??0));
        case "action": return {siid:params.siid,aiid:params.aiid,code:0,out:[{piid:6,value:0}]};
        case "get_properties":
        case "set_properties":
            return params.map(({siid,piid})=>{
                if (method==="set_properties") return {siid,piid,code:0};
                const value = ({"4.50":"[]","4.23":0x020a01,"4.18":"0","7.2":"EN","24.3":"DE"})[siid+"."+piid]??1;
                return {siid,piid,code:0,value};
            });
        default: return ["ok"];
    }
}

function msmart(hex, options={}, variant) {
    if (options.fireAndForget) return;
    const req = Packet.FROM_BYTES(Buffer.from(hex,"hex"));
    const p = req.payload;
    const modern = p[0]===170;
    const id = modern ? p[2] : p[0]*256+p[1];
    let response;
    if (req.messageType===2) response=modern?[170,1,id,0]:[...p];
    else if (id===1 || id===0x3201) {
        response=Array(74).fill(0);
        Object.assign(response,modern?{0:170,1:1,2:1,3:6,8:3,9:8,10:2,11:33,13:78,14:10,18:1,19:1}:{0:50,1:1,2:8,7:2,8:4,9:3,10:71,12:93,13:5,18:1});
    } else {
        const body=({32:[0,2,0,0,0,0], [0x3208]:[0,2,0,0,0,0],36:[1,10,0,11,0,90,0],
            [0x3508]:[0,10,0,11],48:[1,2],144:[1,22,30,6,15],147:[1,12,3,15,2],148:[6,0,100],
            170:[2,2,0,0,1,0,1,1,0],171:[2,5]})[id]??[0];
        if (variant==="normalRead" && id===0x3205) {
            response=[0x32,5,1,22,30,6,15];
        } else {
            response=[...p.slice(0,modern?3:2),...body];
        }
    }
    return new Packet({messageType:req.messageType,payload:Buffer.from(response)});
}

async function run({model,mode,name,method,resource,body,variant,operations}) {
    host=[];
    rooms=variant==="storedRooms"?{rooms:[{id:3,name:"Study",groundMaterialType:2}]}:undefined;
    const robot = new robots[model]({
        config:{get:key=>key==="embedded"?mode==="embedded":{}},
        valetudoEventStore:new EventStore({})
    });
    Object.defineProperty(robot,"deviceId",{value:123});
    if (robot.miotHelper) robot.miotHelper.postWriteDelay=0;
    const wire=[];
    robot.pollMap=()=>{};
    robot.sendCommand=async (command,params)=>{
        assert(wire.length<64,"excessive commands in fixture");
        if (model.startsWith("Midea")) {
            const result=msmart(command,params,variant);
            wire.push([command,result?.toHexString()??null]);
            return result;
        }
        let result=miio(command,params);
        if (variant==="normalRead") {
            if (command==="get_recover_maps") result=[[12,1700000000],[15,1700100000]];
            if (command==="get_notdisturb") result=[1,22,30,6,15];
            if (command==="get_dnd_timer") result=[{enabled:1,start_hour:22,start_minute:30,end_hour:6,end_minute:15}];
            if (command==="get_properties") {
                for (const row of result) row.value=[null,true,"22:30","06:15"][row.piid];
            }
        }
        if (variant==="nullLanguage") result={curVoice:null,targetVoice:"",progress:0};
        if (variant==="normalVoice") {
            if (command==="get_downloadstatus") result={curVoice:"de",targetVoice:"",progress:0};
            if (command==="get_properties" && params[0].piid===3 && params[0].siid===7) {
                result[0].value='{"state":"downloading","progress":42}';
            }
        }
        wire.push(copy([{method:command,params:params??[]},result]));
        return result;
    };
    if (variant==="loadedMap") {
        if (model.startsWith("Roborock")) {
            robot.parseAndUpdateState({map_status:23,lab_status:3});
            await robot.parseMap(Buffer.from(maps.roborock));
        } else if (model.startsWith("Midea")) {
            robot.mapHacksProvider.getRoomMetadata=()=>midea.rooms;
            for (const [kind,data] of midea.updates) await robot.mapParser.update(kind,copy(data));
            robot.state.map=robot.mapParser.getCurrentMap();
        } else {
            const data=model.startsWith("Viomi")?maps.viomi:maps.dreame;
            await robot.parseMap(await robot.preprocessMap(Buffer.from(data)));
        }
    }
    const calls=[];
    const capability=robot.capabilities[name];
    const bases = [];
    if (capability) {
        if (resource==="presets") {
            assert(capability instanceof PresetSelectionCapability);
            if (model.startsWith("Viomi") && name==="WaterUsageControlCapability") {
                assert.notEqual(capability.getPresets, PresetSelectionCapability.prototype.getPresets);
            } else {
                assert.equal(capability.getPresets, PresetSelectionCapability.prototype.getPresets);
                bases.push("PresetSelectionCapability");
            }
        }
        if (name==="DuststreamingCapability" && resource==="properties") {
            assert(capability instanceof ValetudoBasedCapability);
            bases.push("ValetudoBasedCapability");
        }
        for (const op of new Set(operations)) {
            const original=capability[op];
            capability[op]=function(...args){
                calls.push(op);
                return original.apply(this,args);
            };
        }
    }
    const router=new Router({robot,validator:(req,res,next)=>next()}).getRouter();
    if (model.startsWith("Mock")) Math.random=()=>0.5;
    const before=copy(robot.state.attributes);
    let mapUpdates=0;
    robot.onMapUpdated(()=>mapUpdates++);
    const result=await new Promise((resolve,reject)=>{
        const res={
            code:200,
            status(code){this.code=code;return this;},
            sendStatus(code){resolve([code,null]);},
            json(value){resolve([this.code,value]);},
            send(value){resolve([this.code,value??null]);}
        };
        const url="/"+name+(resource?"/"+resource:"");
        router({method,url,path:url,body},res,err=>err?reject(err):resolve(null));
    });
    assert.equal(pending,undefined);
    const hooks=mounted.get(capability)??[];
    assert.deepEqual(hooks.map(h=>h[1]),capability?["preInit","initRoutes"]:[]);
    return copy({hooks,bases,before,wire,result,host,calls,after:robot.state.attributes,mapUpdates});
}
(async ()=>{
    // The original distributes a universal registry. Scope the factory to
    // the same vendor exports as each native package, only in this process.
    const factory=backend("./core/ValetudoRobotFactory");
    const denied={};
    const catalog={...robots};
    for (const vendor of ["roborock","dreame","viomi","midea"]) {
        const available=backend("./robots/"+vendor);
        for (const name of Object.keys(catalog)) if (!available[name]) delete robots[name];
        denied[vendor]={};
        for (const implementation of Object.keys(catalog)) {
            if (available[implementation]) continue;
            const config={implementation};
            try {
                factory.getRobotImplementation({get:()=>config});
                throw Error("unexpected selection");
            } catch (e) {
                assert.equal(e.message,`Couldn't find implementation "${implementation}"`);
                assert.deepEqual(config,{implementation});
                denied[vendor][implementation]=e.message;
            }
        }
        Object.assign(robots,catalog);
    }
    save("denied.json",JSON.stringify(denied));
    const rows=[];
    for(const request of requests) {
        try { rows.push(await run(request)); }
        catch(error) {console.error(request); throw error;}
    }
    save("reference.json",JSON.stringify(rows));
    process.exit(0);
})().catch(error=>{console.error(error);process.exit(1);});
