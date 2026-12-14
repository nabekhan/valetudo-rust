// Compare against original classes without opening listeners or loading device material.
const fs = require("node:fs");
const assert = require("node:assert/strict");
const root = "../../../backend/lib/";
const midea = root + "robots/midea/";
require.cache[require.resolve(midea+"MideaConst")] = {loaded:true,exports:{}};
const Cloud = require(root+"msmart/MSmartDummycloud");
Cloud.prototype.setupMQTT = Cloud.prototype.setupHTTP = () => {};
require(root+"utils/misc").sleep = async () => {};
require(root+"Logger").warn = () => {};
const models = require(midea);
const Base = require(midea+"MideaValetudoRobot");
const Legacy = require(midea+"MideaE20ValetudoRobot");
function errors(C) {
    const result = {};
    for(let t=1;t<=3;t++) for(let d=0;d<=255;d++) {
        const e = C.prototype.mapErrorCode(t,d);
        if(!e.message.startsWith("Unknown error ")) result[t+"-"+d]=e;
    }
    return result;
}
const tables = {legacy:errors(Legacy),modern:errors(Base)};
function save(path,data) {
    const file=__dirname+"/"+path;
    const text=JSON.stringify(data,null,2)+"\n";
    if(process.argv.includes("--check")) assert.equal(fs.readFileSync(file,"utf8"),text);
    else fs.writeFileSync(file,text);
}
save("../src/midea/errors.json",tables);
const clone=x=>JSON.parse(JSON.stringify(x));
const samples={};
for(const [name,C] of Object.entries(models)) {
    let events=[];
    const r=new C({config:{get:()=>false},valetudoEventStore:{raise:e=>events.push(e.message)}});
    r.pollMap=()=>events.push("poll");
    r.onStateAttributesUpdated(()=>events.push("attributes"));
    const steps=[];
    samples[name]={initial:clone(r.state.attributes),caps:Object.keys(r.capabilities),steps};
    for(const data of [
        {battery_percent:81,work_status:2,fan_level:4,water_level:name.includes("J15")?115:2,mopMode:0,elevator_switch:true,station_work_status:4,has_mop:true,job_state:1},
        {work_status:12,battery_percent:77},{work_status:12,battery_percent:100},
        {work_status:16,station_error_code:106},{station_error_code:152},{station_error_code:13},
        {work_status:name.includes("E20")?11:9,error_type:1,error_desc:2,station_error_code:0},
        {error_desc:255},{work_status:6,job_state:0,station_work_status:50},
        {work_status:5,fan_level:2,water_level:1,elevator_switch:false,mopMode:3}
    ]) {
        r.parseAndUpdateState(data);
        steps.push({data,attributes:clone(r.state.attributes),events});
        events=[];
    }
}
save("midea.json",samples);
console.log(Object.keys(samples).length,"Midea models",Object.keys(tables.legacy).length+Object.keys(tables.modern).length,"error mappings");

const Packet=require(root+"msmart/MSmartPacket");
const fixture=require("../../protocols/tests/midea.json");
async function capture(name, C){
    const r=new C({config:{get:()=>false},valetudoEventStore:{raise:()=>{}}});
    let wire=[], steps=[], polls=0, refreshed=false, saved=0, ack=0;
    r.pollMap=()=>polls++;
    r.onStateAttributesUpdated(()=>refreshed=true);
    r.handleMapUpdate=(kind,data)=>r.mapParser.update(kind,data);
    r.mapHacksProvider.getRoomMetadata=()=>fixture.rooms;
    for(const [kind,data] of fixture.updates) await r.mapParser.update(kind,data);
    r.state.map=r.mapParser.getCurrentMap();
    r.sendCommand=async (command,options={})=>{
        if(options.fireAndForget) {wire.push({command,target:options.target});return;}
        const req=Packet.FROM_BYTES(Buffer.from(command,"hex"));
        const p=req.payload, modern=p[0]===170;
        const id=modern?p[2]:p[0]*256+p[1];
        let response;
        if(req.messageType===2) response=modern?[170,1,id,ack]:[...p];
        else if(id===1||id===0x3201){
            response=Array(74).fill(0);
            if(modern) Object.assign(response,{0:170,1:1,2:1,3:6,8:3,9:8,10:name.includes("J15Max")?115:2,11:33,13:78,14:10,18:1,19:1,28:3,34:2,45:1,50:16,53:9,55:2,56:80,57:3,59:2,63:8,65:32,68:56,70:74,73:8});
            else Object.assign(response,{0:50,1:1,2:8,7:2,8:4,9:3,10:71,12:93,13:5,18:1,28:1,29:2,32:20,36:1,42:1});
        }else{
            const body={
                32:[0,2,0,0,saved,0], [0x3208]:[0,2,0,0,saved,0],
                36:[1,10,0,11,0,90,0], [0x3508]:[0,10,0,11],
                39:[0],[0x3512]:[0],48:[1,2],
                144:[1,22,30,6,15],[0x3205]:[1,22,30,6,15],
                147:[1,12,3,15,2],148:[6,0,100],170:[2,2,0,0,1,0,1,1,0],171:[2,5],
                [0x3510]:[1]
            }[id]??[0];
            response=[...p.slice(0,modern?3:2),...body];
        }
        const reply=new Packet({messageType:req.messageType,payload:Buffer.from(response)});
        wire.push({command,reply:reply.toHexString()});
        return reply;
    };
    const cap=r.capabilities;
    async function call(key,method,...args){
        if(key&&!cap[key+"Capability"])return;
        let value,error;
        try{
            value=await (key?cap[key+"Capability"]:r)[method](...args);
            if(method==="getStatistics") value.forEach(p=>delete p.timestamp);
            if(method==="getQuirks") value.sort((a,b)=>a.id.localeCompare(b.id));
        }catch(e){error=e.message}
        steps.push(clone({key,method,args,value,error,wire,polls,attributes:refreshed?r.state.attributes:undefined}));
        wire=[];polls=0;refreshed=false;
    }
    await call("","executeMapPoll");
    for(const m of ["start","start","stop","home","pause"])await call("BasicControl",m);
    await call("CurrentStatistics","getStatistics");
    for(const [key,c] of Object.entries(cap)){
        const k=key.replace(/Capability$/,"");
        if(c.presets) for(const p of c.presets) await call(k,"selectPreset",p.name);
        if(c.isEnabled)for(const m of ["isEnabled","enable","disable"])await call(k,m);
        for(const m of ["getDuration","getInterval","getTemperature","getMode","getRoute"]){
            if(c[m]){
                await call(k,m);
                const prop=Object.values(c.getProperties())[0];
                for(const v of prop)await call(k,m.replace("get","set"),v);
            }
        }
    }
    for(const [k,m] of [["Locate","locate"],["SpeakerVolumeControl","getVolume"],["AutoEmptyDockManualTrigger","triggerAutoEmpty"],["MopDockCleanManualTrigger","startCleaning"],["MopDockCleanManualTrigger","stopCleaning"],["MopDockDryManualTrigger","startDrying"],["MopDockDryManualTrigger","stopDrying"],["DoNotDisturb","getDndConfiguration"],["MapSegmentation","getSegments"],["CombinedVirtualRestrictions","getVirtualRestrictions"],["Quirks","getQuirks"]])await call(k,m);
    for(const q of cap.QuirksCapability?.quirks??[]) for(const v of q.options)await call("Quirks","setQuirkValue",q.id,v);
    await call("SpeakerVolumeControl","setVolume",31);
    await call("DoNotDisturb","setDndConfiguration",{enabled:true,start:{hour:23,minute:5},end:{hour:8,minute:0}});
    const a={id:"1"},b={id:"2"};
    const points={pA:{x:0,y:5},pB:{x:0,y:10},pC:{x:10,y:10},pD:{x:10,y:5}};
    await call("MapSegmentation","executeSegmentAction",[b,a],{iterations:3});
    await call("ZoneCleaning","start",{zones:[{points},{points}],iterations:2});
    await call("MappingPass","startMapping");
    saved=5;
    await call("MappingPass","startMapping");
    await call("MapSegmentRename","renameSegment",a,"Room");
    ack=1;
    await call("FanSpeedControl","selectPreset","low");
    await call("WaterUsageControl","selectPreset","low");
    await call("OperationModeControl","selectPreset","vacuum");
    await call("MopDockMopWashTemperatureControl","setTemperature","warm");
    ack=0;
    await call("MapSegmentEdit","joinSegments",a,b);
    await call("MapSegmentEdit","splitSegment",a,points.pA,points.pB);
    await call("MapSegmentMaterialControl","setMaterial",a,"tile");
    await call("CombinedVirtualRestrictions","setVirtualRestrictions",{virtualWalls:[{points}],restrictedZones:[{type:"regular",points},{type:"mop",points}]});
    await call("MapReset","reset");
    for(const [key,method] of [
        ["FanSpeedControl","selectPreset"],["CleanRouteControl","setRoute"],
        ["CarpetSensorModeControl","setMode"],["AutoEmptyDockAutoEmptyIntervalControl","setInterval"],
        ["AutoEmptyDockAutoEmptyDurationControl","setDuration"],["MopDockMopDryingTimeControl","setDuration"],
        ["MopDockMopWashTemperatureControl","setTemperature"]
    ]) await call(key,method,"invalid");
    await call("ZoneCleaning","start",{zones:Array(6).fill({points})});
    await call("MapSegmentation","executeSegmentAction",Array(11).fill(a));
    await call("CombinedVirtualRestrictions","setVirtualRestrictions",{virtualWalls:Array(11).fill({points}),restrictedZones:[]});
    for(const q of cap.QuirksCapability?.quirks??[]) await call("Quirks","setQuirkValue",q.id,"invalid");
    return steps;
}
(async()=>{
    const traces={};
    for(const name of ["MideaE20PlusValetudoRobot","MideaJ12UltraValetudoRobot","MideaJ15MaxUltraValetudoRobot"]){
        traces[name]=await capture(name,models[name]);
        console.log(name,traces[name].length,"steps",traces[name].filter(s=>s.error).length,"expected failures");
    }
    save("midea-wire.json",traces);
})().catch(e=>{console.error(e);process.exitCode=1});
