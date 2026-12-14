// Offline oracle. Run with --check to compare committed observations.
// Skip only the MiIO constructor to avoid device files, listeners and timers.
// The real model constructors, reducers, capabilities and entity classes run.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const robots = require("../../../backend/lib/robots");
const RR = require("../../../backend/lib/robots/roborock/RoborockValetudoRobot");
const Base = require("../../../backend/lib/core/ValetudoRobot");
const Logger = require("../../../backend/lib/Logger");
Object.setPrototypeOf(RR, Base);
require("../../../backend/lib/utils/Tools").IS_LOWMEM_HOST = () => false;
const firmware = {
    "/etc/rr-info":"Version:12.34_5678",
    "/etc/os-release":"NAME=Test\nROBOROCK_VERSION=2.34_9876"
};
Logger.warn = () => {};
const clone = value => JSON.parse(JSON.stringify(value));
const defaults = clone(Base.DEFAULT_MAP);
delete defaults.metaData.nonce;
assert.deepStrictEqual(defaults, require("../src/roborock/default_map.json"));
const offset = 330;
Date.prototype.getTimezoneOffset = () => offset;
const errors = [];
for (const code of [...Array(124).keys(), -1, 999, null, "1", undefined]) {
    errors.push({code, result:RR.MAP_ERROR_CODE(code)});
}
const points = {
    pA:{x:501.87,y:100.25}, pB:{x:300,y:100.25},
    pC:{x:300,y:400}, pD:{x:501.87,y:400}
};
const one = {id:"17"}, two = {id:"4"};
const models = {};
const profileSet = new Map();
const responses = {
    get_status:[{clean_time:"47",clean_area:"12250",map_status:23,lab_status:3}],
    get_consumable:[{
        main_brush_work_time:90,side_brush_work_time:720001,filter_work_time:8550,
        sensor_dirty_time:108000,cleaning_brush_work_times:99,strainer_work_times:153,
        dust_collection_work_times:9
    }],
    get_carpet_mode:[{enable:1,stall_time:311,current_low:2,current_high:7,current_integral:100,extra:9}],
    get_wash_towel_mode:{wash_mode:1},get_smart_wash_params:{smart_wash:0,wash_interval:900},
    get_led_status:[1],get_flow_led_status:{status:0},get_camera_status:[7],
    get_child_lock_status:{lock_status:1},get_collision_avoid_status:{status:0},
    get_clean_follow_ground_material_status:{status:1},app_get_dryer_setting:{status:1,on:{dry_time:7201}},
    get_room_mapping:[[17,"Hall"],[9,"Office"],[4,"Bath"]]
};

async function collect(model) {
    let events = [], wire = [], polls = 0;
    const r = new robots[model]({config:{get:()=>false},valetudoEventStore:{
        raise:e=>events.push(e.message || e.id), setProcessed:id=>events.push("processed:"+id)
    }});
    r.pollMap = () => polls++;
    r.onMapUpdated(()=>events.push("map"));
    r.onStateAttributesUpdated(()=>events.push("attributes"));
    const capabilities = Object.keys(r.capabilities);
    const data = models[model] = {capabilities,initial:clone(r.state.attributes),states:[],commands:[]};
    const embedded = new robots[model]({config:{get:key=>key==="embedded"}});
    data.embedded = Object.keys(embedded.capabilities);
    data.identity = {implementation:model,manufacturer:r.getManufacturer(),modelName:r.getModelName(),modelDetails:r.getModelDetails()};
    const {readFileSync,existsSync,statSync} = fs;
    try {
        // Only in-memory values can reach host-dependent getters.
        fs.readFileSync = file => Buffer.from(firmware[file]);
        fs.statSync = () => ({isFile:()=>false});
        data.properties = embedded.getProperties();
        data.paths = [false,true].map(reserve=>{
            fs.existsSync = file => reserve && file==="/mnt/reserve/device.conf";
            embedded.setEmbeddedParameters();
            return [embedded.deviceConfPath, embedded.tokenFilePath];
        });
        data.capProperties = Object.fromEntries(Object.entries(embedded.capabilities)
            .map(([name,c])=>[name,c.getProperties()]).filter(([,p])=>Object.keys(p).length));
        if (r.capabilities.DuststreamingCapability) data.camera = r.capabilities.DuststreamingCapability.manager.buildDuststreamerArgs();
    } finally {
        Object.assign(fs,{readFileSync,existsSync,statSync});
    }
    const state = input => {
        events = []; polls = 0;
        let error;
        try {r.parseAndUpdateState(input);} catch(e){error=e.message;}
        data.states.push({input,attributes:clone(r.state.attributes),events,polls,error,
            lab:r.labStatus,map:r.mapStatus});
    };
    state({state:23,in_cleaning:0,battery:100,water_box_status:1,water_box_carriage_status:1,
        fan_power:r.fanSpeeds.medium,water_box_mode:201,lab_status:3,map_status:43});
    if (model==="RoborockG10SValetudoRobot") {
        for (const code of [...Array(31).keys(),100,101,444]) state({state:code,battery:30,error_code:6,in_cleaning:0});
        for (const input of [
            {state:12}, {state:12,error_code:101}, {state:10,in_cleaning:2}, {state:6}, {state:8},
            {battery:100}, {state:10,in_cleaning:3}, {state:10}, {state:6,in_cleaning:0}, {state:10},
            {state:5}, {state:8,battery:null}, {water_box_status:0,water_box_carriage_status:0},
            {fan_power:109,water_box_mode:206}, {lab_status:2,map_status:253}, {fan_power:0}
        ]) state(input);
    }
    async function run(cap, method, args=[], replies={}, before) {
        const name = cap+"Capability";
        assert.ok(r.capabilities[name],model+" "+name);
        if (before) r.parseAndUpdateState(before);
        polls = 0; events = []; wire = [];
        r.sendCommand = async (method,params=[],options={}) => {
            const result = replies[method] ?? responses[method] ?? ["ok"];
            wire.push({method,params,options,result});
            return result;
        };
        let value, error;
        try {
            value = await r.capabilities[name][method](...args);
            if (method==="getQuirks") value.sort((a,b)=>a.id.localeCompare(b.id));
            if (method==="getStatistics") for (const p of value) delete p.timestamp;
        } catch(e) {error=e.message;}
        data.commands.push(clone({name,method,args,before,wire,value:value??null,error,polls,events}));
    }
    for (const cap of ["FanSpeedControl","WaterUsageControl"]) {
        const c = r.capabilities[cap+"Capability"];
        if (!c) continue;
        await run(cap,"getPresets");
        for(const p of c.getPresets()) await run(cap,"selectPreset",[p]);
    }
    if (r.capabilities.CarpetSensorModeControlCapability) await run("CarpetSensorModeControl","setMode",["lift"]);
    const manual = "HighResolutionManualControl";
    if (model.includes("V1") || model.includes("G10S")) {
        await run(manual,"enableManualControl");
        await run(manual,"manualControlActive");
        for(const velocity of [-1,1]) await run(manual,"manualControl",[{angle:60,velocity}]);
        await run(manual,"disableManualControl");
        await run(manual,"manualControlActive");
    }
    for(const cap of capabilities){
        const c = r.capabilities[cap];
        if (!profileSet.has(c.constructor.name)) profileSet.set(c.constructor.name, model);
    }
    if (model.includes("M1S")||model.includes("G10S")) {
        await run("MapSegmentation","executeSegmentAction",[[one,two],{iterations:3,customOrder:true}]);
        await run("MapSegmentation","executeSegmentAction",[[two]]);
        for (const method of ["enable","isEnabled","disable"]) await run("PersistentMapControl",method);
        await run("MapReset","reset",[],{[model.includes("M1S")?"reset_map":"del_map"]:["fail"]});
        await run("MapReset","reset");
    }
    if (model.includes("M1S")) {
        await run("MapSnapshot","getSnapshots",[],{get_recover_maps:[[3,"1666053532"],[6,1700000000]]});
        await run("MapSnapshot","getSnapshots",[],{get_recover_maps:"no"});
        await run("MapSnapshot","restoreSnapshot",[two]);
    }
    if (model.includes("G10S")||model.includes("S7Valetudo")||model.includes("S5Valetudo")) {
        await run("ConsumableMonitoring","getConsumables");
        const quirks = r.capabilities.QuirksCapability.quirks;
        await run("Quirks","getQuirks");
        for(const q of quirks) for(const v of q.options) await run("Quirks","setQuirkValue",[q.id,v]);
    }
    if (!model.includes("G10S")) return;
    for(const method of ["start","stop","pause","home"]) await run("BasicControl",method,[],{},{state:5});
    for(const n of [2,3,0]) await run("BasicControl","start",[],{},{state:10,in_cleaning:n});
    await run("FanSpeedControl","selectPreset",["bogus"]);
    await run("WaterUsageControl","selectPreset",["bogus"]);
    await run("Locate","locate");
    await run("GoToLocation","goTo",[{coordinates:points.pA}]);
    await run("ZoneCleaning","start",[{zones:[{points}],iterations:2}]);
    await run("ZoneCleaning","start",[{zones:[{points}]}]);
    await run("CombinedVirtualRestrictions","setVirtualRestrictions",[{virtualWalls:[{points}],restrictedZones:[{type:"mop",points},{type:"regular",points}]}]);
    await run("MapSegmentEdit","joinSegments",[one,two]);
    await run("MapSegmentEdit","splitSegment",[one,points.pA,points.pB]);
    for (const material of ["generic","tile","wood","wood_horizontal","wood_vertical","unknown"]) await run("MapSegmentMaterialControl","setMaterial",[one,material]);
    await run("MapSegmentRename","renameSegment",[one,"missing"]);
    await run("MapSegmentRename","renameSegment",[one,"123456789012345678901234"]);
    await run("MapReset","reset",[],{},{map_status:0});
    await run("MapReset","reset",[],{manual_segment_map:[0]},{map_status:253});
    await run("MapReset","reset",[],{manual_segment_map:[1]},{map_status:253});
    await run("MappingPass","startMapping");
    await run("SpeakerTest","playTestSound");
    await run("SpeakerVolumeControl","getVolume",[],{get_sound_volume:[42]});
    await run("SpeakerVolumeControl","setVolume",[33]);
    await run("DoNotDisturb","getDndConfiguration",[],{get_dnd_timer:[{enabled:1,start_hour:18,start_minute:30,end_hour:23,end_minute:59}]});
    await run("DoNotDisturb","setDndConfiguration",[{enabled:true,start:{hour:1,minute:11},end:{hour:8,minute:6}}]);
    await run("DoNotDisturb","setDndConfiguration",[{enabled:false}]);
    for(const v of [[8,4567,3,[]],{clean_area:202050,clean_count:9,clean_time:211},[1]]) await run("TotalStatistics","getStatistics",[],{get_clean_summary:v});
    await run("CurrentStatistics","getStatistics");
    for(const c of r.capabilities.ConsumableMonitoringCapability.getProperties().availableConsumables) await run("ConsumableMonitoring","resetConsumable",[c.type,c.subType]);
    await run("ConsumableMonitoring","resetConsumable",["brush","none"]);
    for(const sid_in_use of [1,2,3,10000,4]) await run("VoicePackManagement","getCurrentVoiceLanguage",[],{get_current_sound:[{sid_in_use}]});
    for(const opts of [{language:"en"},{url:"http://127.0.0.1/voice",hash:"abc"},{url:"http://127.0.0.1/custom"}]) await run("VoicePackManagement","downloadVoicePack",[opts]);
    for(const [state,error] of [[0,0],[1,0],[2,0],[3,0],[4,0],[1,2],[1,13],[1,98]]) await run("VoicePackManagement","getVoicePackOperationStatus",[],{get_sound_progress:[{state,error,progress:29}]});
    for(const cap of ["CarpetModeControl","CollisionAvoidantNavigationControl","FloorMaterialDirectionAwareNavigationControl","KeyLock","MopDockMopAutoDryingControl","ObstacleAvoidanceControl","PetObstacleAvoidanceControl"]) {
        for(const method of ["isEnabled","enable","disable"]) await run(cap,method);
    }
    for(const carpet_clean_mode of [0,1,2,3,4]) await run("CarpetSensorModeControl","getMode",[],{get_carpet_clean_mode:[{carpet_clean_mode}]});
    for(const mode of ["off","avoid","invalid"]) await run("CarpetSensorModeControl","setMode",[mode]);
    for(const n of [300,301]){
        await run("CleanRouteControl","getRoute",[],{get_mop_mode:[n]});
        await run("CleanRouteControl","setRoute",[n===301?"deep":"normal"]);
    }
    for(const mode of [0,1,2,4,3]) await run("AutoEmptyDockAutoEmptyDurationControl","getDuration",[],{get_dust_collection_mode:{mode}});
    for(const d of ["auto","short","medium","long","invalid"]) await run("AutoEmptyDockAutoEmptyDurationControl","setDuration",[d]);
    for(const status of [0,1]){
        await run("AutoEmptyDockAutoEmptyIntervalControl","getInterval",[],{get_dust_collection_switch_status:{status}});
        await run("AutoEmptyDockAutoEmptyIntervalControl","setInterval",[status?"normal":"off"]);
    }
    for(const get_sound_progress of [[],[0],[{state:1}],[{state:5,error:0}]]) {
        await run("VoicePackManagement","getVoicePackOperationStatus",[],{get_sound_progress});
    }
    for(const app_get_dryer_setting of [{}, {on:null}, {on:{}}]) {
        await run("MopDockMopDryingTimeControl","getDuration",[],{app_get_dryer_setting});
    }
    for(const dry_time of [7200,7200.2,7201,10800,10801]) await run("MopDockMopDryingTimeControl","getDuration",[],{app_get_dryer_setting:{on:{dry_time}}});
    for(const d of ["2h","3h","4h","5h"]) await run("MopDockMopDryingTimeControl","setDuration",[d]);
    await run("AutoEmptyDockManualTrigger","triggerAutoEmpty");
    for(const action of ["start","stop"]){
        await run("MopDockCleanManualTrigger",action+"Cleaning");
        await run("MopDockDryManualTrigger",action+"Drying");
    }
    for(const info of [
        "unknown_method", {bssid:""},
        {bssid:"synthetic",ip:"127.0.0.1",ssid:"Test",rssi:"-55"},
        {bssid:"synthetic",ip:"127.0.0.1",rssi:"-56.4 dBm"},
        {bssid:"synthetic",ssid:"Test",rssi:-32.4}
    ]) await run("WifiConfiguration","getWifiStatus",[],{get_network_info:info});
    await run("WifiConfiguration","setWifiConfiguration",[{ssid:"Test",credentials:{type:"wpa2_psk",typeSpecificSettings:{password:"synthetic"}}}]);
    for (const wash_interval of [120,300,600,901,1200,1800,2700,3000]) {
        await run("Quirks","getQuirks",[],{get_smart_wash_params:{smart_wash:0,wash_interval}});
    }
    for (const bits of [0,1,2,3]) {
        for (const cap of ["ObstacleAvoidanceControl","PetObstacleAvoidanceControl"]) {
            await run(cap,"enable",[],{get_camera_status:bits});
            await run(cap,"disable",[],{get_camera_status:bits});
        }
    }
    await run("PersistentMapControl","enable",[],{get_status:[{lab_status:1,map_status:3}]});
    await run("CurrentStatistics","getStatistics",[],{get_status:[{clean_time:"80sec"}]});
    await run("Quirks","getQuirks",[],{get_smart_wash_params:{smart_wash:1},get_led_status:[99],get_wash_towel_mode:{wash_mode:2}});
}

async function discrete() {
    const Manual = require("../../../backend/lib/robots/roborock/capabilities/RoborockManualControlCapability");
    let wire;
    const controller = new Manual({robot:{sendCommand:async(method,params)=>{
        wire.push({method,params});
        return ["ok"];
    }}});
    const cases = [];
    for (const [method,...args] of [
        ["getProperties"],["enableManualControl"],["manualControlActive"],
        ...controller.getProperties().supportedMovementCommands.map(v=>["manualControl",v]),
        ["manualControl","bad"],["disableManualControl"],["manualControlActive"]
    ]){
        wire = [];
        try { cases.push({method,args,wire,value:await controller[method](...args)}); }
        catch(e){ cases.push({method,args,wire,error:e.message}); }
    }
    return cases;
}

async function mapFlow() {
    const r = new robots.RoborockS7ValetudoRobot({config:{get:()=>false},valetudoEventStore:{raise:()=>{}}});
    const steps = [];
    let wire, updates, polls;
    r.onMapUpdated(()=>updates++);
    r.pollMap=()=>polls++;
    const setup = replies=>{
        wire=[]; updates=0; polls=0;
        r.sendCommand=async(method,params=[],options={})=>{
            assert.ok(replies.length,method);
            const result=replies.shift();
            wire.push({method,params,options,result});
            return result;
        };
    };
    const poll=async(state,...replies)=>{
        r.parseAndUpdateState({state,in_cleaning:0});
        setup(replies);
        const result=await r.executeMapPoll();
        const interval=r.determineNextMapPollInterval(result);
        steps.push({state,wire,result,interval});
    };
    const upload=async(file,...replies)=>{
        setup(replies);
        let bytes=fs.readFileSync(path.join(__dirname,"../../../backend/test/lib/robots/roborock/res/map",file+".bin"));
        if (bytes[0]===0x1f) bytes=await r.preprocessMap(bytes);
        const map=await r.parseMap(bytes);
        const segments=map.layers.filter(l=>l.type==="segment").map(l=>l.metaData);
        steps.push({file,wire,updates,segments,meta:{...map.metaData,nonce:undefined}});
    };
    await poll(3,["retry"],["retry"]);
    await poll(5,["ok"]);
    const file="S5_FW2008_with_segments";
    await upload(file,[[2,"Bedroom"],[1,"Kitchen"],[7,"Other"]]);
    await upload(file);
    setup([["ok"],[[2,"Bath"],[1,"Kitchen"]]]);
    const args=[{id:"2"},"Bath"];
    await r.capabilities.MapSegmentRenameCapability.renameSegment(...args);
    steps.push({args,wire,polls});
    await upload(file);
    await upload("S8_FW1286_with_obstacles",[[17,"Hall"]]);
    await upload(file,"unknown_method");
    await poll(8,["retry"],["retry"]);
    await poll(8,"unknown_method",["ok"]);
    await poll(8,["ok"]);
    await poll(8,["retry"]);
    await poll(8,["ok"]);
    return steps;
}

(async()=>{
    for(const model of Object.keys(robots).filter(n=>n.startsWith("Roborock")).sort()) await collect(model);
    const fixture = clone({offset,firmware,errors,models,maps:await mapFlow(),discrete:await discrete()});
    const file = path.join(__dirname,"roborock.json");
    if(process.argv.includes("--check")) assert.deepStrictEqual(fixture,JSON.parse(fs.readFileSync(file)));
    else {
        // Keep individual observations on separate lines for reviewing diffs.
        const encode = v=>JSON.stringify(v);
        const rows = list=>"["+list.map(encode).join(",\n")+"]";
        const group = Object.entries(fixture.models).map(([key,{commands,states,...profile}])=>{
            return encode(key)+":"+encode(profile).slice(0,-1)+',\n"states":'+rows(states)+',\n"commands":'+rows(commands)+'}';
        });
        process.stdout.write('{"offset":'+offset+',"firmware":'+encode(firmware)+
            ',\n"errors":'+rows(fixture.errors)+',\n"models":{\n'+group.join(",\n")+
            '},\n"maps":'+rows(fixture.maps)+',\n"discrete":'+rows(fixture.discrete)+'}\n');
    }
    console.error(Object.keys(models).length,"models,",profileSet.size,"capability classes,",Object.values(models).reduce((n,m)=>n+m.commands.length,0),"operations");
})().catch(e=>{console.error(e);process.exitCode=1;});
