// Offline oracle. Use the original constructors without MiIO startup, sockets or device files.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const robots = require("../../../backend/lib/robots");
const D = require("../../../backend/lib/robots/dreame/DreameValetudoRobot");
const Gen4 = require("../../../backend/lib/robots/dreame/DreameGen4ValetudoRobot");
const Base = require("../../../backend/lib/core/ValetudoRobot");
Object.setPrototypeOf(D, Base);
const Logger = require("../../../backend/lib/Logger");
Logger.warn = Logger.info = ()=>{};
const clone = value=>JSON.parse(JSON.stringify(value));
function record(file,data) {
    file = path.join(__dirname,file);
    if(process.argv.includes("--check")) assert.deepStrictEqual(JSON.parse(fs.readFileSync(file)),clone(data));
    else if(file.endsWith("/dreame.json")) {
        // One record per line keeps model and wire diffs local.
        const rows=Object.entries(data).map(([key,model])=>{
            const {states,commands,...meta}=model;
            const lines=records=>records.map(record=>JSON.stringify(record)).join(",\n");
            return JSON.stringify(key)+":"+JSON.stringify(meta).slice(0,-1)+
                ',\n"states":[\n'+lines(states)+'],\n"commands":[\n'+lines(commands)+']}';
        });
        fs.writeFileSync(file,"{\n"+rows.join(",\n")+"\n}\n");
    } else fs.writeFileSync(file,JSON.stringify(data,null,2)+"\n");
}
process.setMaxListeners(100);
const models={},vectors={};
const errors={};
for(let i=-2;i<=122;i++){
    const {message,severity,subsystem}=D.MAP_ERROR_CODE(String(i));
    if(message!=="Unknown error "+i) errors[i]=[severity.kind,severity.level,subsystem,message];
}
record("../src/dreame/errors.json",errors);
const byCode=table=>Object.fromEntries(Object.entries(table).map(([name,code])=>[code,name]));
const prop=([siid,piid,value])=>({siid,piid,value});
async function collect(name,C) {
    let polls=0,events=[],wire=[];
    const r=new C({config:{get:()=>false},valetudoEventStore:{
        raise:e=>events.push(e.message||e.id),setProcessed:id=>events.push("processed:"+id)
    }});
    r.pollMap=()=>polls++;
    r.onStateAttributesUpdated(()=>events.push("attributes"));
    const caps=r.capabilities;
    const con=caps.ConsumableMonitoringCapability;
    const first=name==="Dreame1CValetudoRobot";
    Object.defineProperty(r,"deviceId",{value:123});
    r.sendCommand=async (method,params)=>{wire.push({method,params});return params.map(p=>({...p,code:0,value:0}));};
    if(first) {
        const parse=r.parseAndUpdateState;
        r.parseAndUpdateState=()=>{};
        await r.pollState();
        r.parseAndUpdateState=parse;
    }
    const poll=first?wire[0].params:r.statePropertiesToPoll;
    models[name]={
        poll:poll.map(p=>[p.siid,p.piid]),
        camera:caps.DuststreamingCapability?.manager.buildDuststreamerArgs(),
        delay:r.miotHelper.postWriteDelay??0,
        detail:!!r.detailedAttachmentReport,gen4:r instanceof Gen4,
        separate_key:r.getCloudSecretFromFS!==D.prototype.getCloudSecretFromFS,
        new_order:!!caps.MapSegmentationCapability?.newOrder,
        modes:byCode(r.operationModes),
        water:byCode(r.waterGrades??D.WATER_GRADES),
        filter_water:!first&&!poll.some(p=>p.siid===4&&p.piid===5),
        consumables:Object.fromEntries(Object.entries(con?.miot_properties??{}).map(([k,p])=>[k,[p.siid,p.piid]])),
        resets:Object.fromEntries(Object.entries(con?.miot_actions??{}).map(([k,p])=>[k.slice(6),[p.siid,p.aiid]]))
    };
    // Timer intervals are verified with the Rust virtual clock. Capture payloads without sleeping.
    r.miotHelper.postWriteDelay=0;
    r.onMapUpdated(()=>events.push("map"));
    const data=vectors[name]={initial:clone(r.state.attributes),caps:Object.keys(caps),states:[],commands:[]};
    const embedded=new C({config:{get:key=>key==="embedded"}});
    if(embedded.capabilities.DuststreamingCapability) embedded.capabilities.DuststreamingCapability.isDuststreamerInstalled=()=>false;
    data.embedded=Object.keys(embedded.capabilities);
    data.properties=Object.fromEntries(Object.entries(embedded.capabilities)
        .map(([key,c])=>[key,c.getProperties()]).filter(([,v])=>Object.keys(v).length));
    data.identity={implementation:name,manufacturer:r.getManufacturer(),modelName:r.getModelName(),modelDetails:r.getModelDetails()};
    let editResponse=0;
    const misc=["AutoDry","CleanRoute","FillinLight","HotWash","LessColl","MaterialDirectionClean",
        "MeticulousTwist","MopScalable","LacuneMopScalable","MopScalable2","CarpetFineClean",
        "SbrushExtrSwitch","MopExtrSwitch","ExtrFreq","SuctionMax"].map(k=>({k,v:1}));
    const values={
        "4.18":"0","4.22":0x83,"4.23":0x020a01,"4.36":2,"4.40":3,"4.50":JSON.stringify(misc),
        "5.1":true,"5.2":"23:09","5.3":"07:00","7.2":"EN","24.3":"DE","7.3":'{"state":"downloading","progress":42}',
        "9.1":0,"10.1":1.258,"11.2":-1,"28.27":0,"28.47":90,"28.1":16
    };
    r.sendCommand=async(method,params,options={})=>{
        let result;
        if(method==="action"){
            result={code:0,siid:params.siid,aiid:params.aiid,out:[]};
            if([6,23].includes(params.siid)){
                if(params.aiid===2) result.out.push({piid:6,value:editResponse});
                else result.out.push({piid:1,value:frame("I")});
            }
        }else {
            result=params.map(({siid,piid})=>{
                const key=siid+"."+piid;
                const value=values[key]??1;
                return method==="get_properties"?{siid,piid,code:0,value}:{siid,piid,code:0};
            });
        }
        wire.push(clone({method,params,options,result}));
        return result;
    };
    function reset(){polls=0;events=[];wire=[];}
    function state(rows){
        reset();
        const input=rows.map(prop);
        r.parseAndUpdateState(input);
        data.states.push(clone({input,polls,events,wire,attributes:r.state.attributes}));
    }
    if(first){
        state([[18,1,2],[18,6,3],[18,20,2],[18,9,1],[2,1,100],[2,2,4],[18,18,0]]);
        state([[22,1,4]]);state([[22,1,0],[18,9,0],[2,2,2]]);
    }else{
        state([[4,1,19],[4,7,1],[4,4,2],[4,5,2],[4,6,1],[3,1,72],[3,2,2],[4,23,133634],[4,25,2],[15,5,1],[27,1,2],[27,2,1],[27,3,1],[27,4,2]]);
        if(name.includes("X40Ultra")||name.includes("D9Valetudo")){
            for(const e of ["68","114","122","68,9,122","130","0","-2","0","68,122"])state([[4,18,e]]);
            for(const i of [0,1,3,4,6,13,20,21,23,42])state([[4,1,i],[4,6,i%4],[15,5,0],[4,25,i]]);
            state([[4,50,JSON.stringify([{k:"SmartHost",v:1},{k:"FluctuationConfirmResult",v:1},{k:"FluctuationTestResult",v:4}])]]);
        }
    }
    if(!first){
        state([[28,1,3],[4,4,98],[4,23,255],[4,6,0]]);
        state([[4,18,"0"],[4,1,0],[3,2,1],[4,7,0],[15,5,0],[4,25,4]]);
    }
    reset();
    await r.pollState();
    data.states.push(clone({poll:true,polls,events,wire,attributes:r.state.attributes}));
    reset();
    await r.executeMapPoll();
    data.mapPoll=clone({events,wire,metadata:r.state.map.metaData});
    delete data.mapPoll.metadata.nonce;
    async function run(key,method,...args){
        reset();
        let value,error;
        try{
            value=await caps[key][method](...args);
            if(method==="getQuirks")value.sort((a,b)=>a.id.localeCompare(b.id));
            if(method==="getStatistics")for(const p of value)delete p.timestamp;
        }catch(e){error=e.message}
        data.commands.push(clone({key,method,args,wire,value:value??null,error,polls,events}));
    }
    const one={id:"7"},two={id:"3"};
    const points={pA:{x:200,y:100},pB:{x:450,y:100},pC:{x:450,y:320},pD:{x:200,y:320}};
    const voice={language:"en",hash:"ABCD",url:"http://127.0.0.1/test"};
    const dnd={enabled:true,start:{hour:23,minute:9},end:{hour:7,minute:0}};
    const cases={
        BasicControl:["start","stop","pause","home"],Locate:["locate"],SpeakerTest:["playTestSound"],
        SpeakerVolumeControl:["getVolume",["setVolume",37]],
        MapSegmentEdit:[["joinSegments",one,two],["splitSegment",one,points.pA,points.pC]],
        MapSegmentRename:[["renameSegment",one,"Küche 🍋"]],
        CombinedVirtualRestrictions:[["setVirtualRestrictions",{virtualWalls:[{points}],restrictedZones:[{type:"regular",points},{type:"mop",points}]}]],
        PendingMapChangeHandling:["hasPendingChange","acceptChange","rejectChange"],
        ZoneCleaning:[["start",{zones:[{points}],iterations:2}]],
        MapSegmentation:[["executeSegmentAction",[one,two],{iterations:2}]],
        MappingPass:["startMapping"],GoToLocation:[["goTo",{coordinates:points.pB}]],
        MapAnnotations:[["setMapAnnotations",[{type:"threshold",points:[points.pB,points.pC]},{type:"curtain",points:[points.pA,points.pB]},
            {type:"ramp",points:[{x:150,y:190},{x:180,y:230},{x:140,y:260},{x:110,y:220}]}]]],
        CurrentStatistics:["getStatistics"],TotalStatistics:["getStatistics"],
        VoicePackManagement:["getCurrentVoiceLanguage",["downloadVoicePack",voice],"getVoicePackOperationStatus"],
        DoNotDisturb:["getDndConfiguration",["setDndConfiguration",dnd]],
        ManualControl:["enableManualControl","manualControlActive",["manualControl","forward"],["manualControl","rotate_clockwise"],"disableManualControl"],
        HighResolutionManualControl:["enableManualControl","manualControlActive",["manualControl",{angle:22.5,velocity:-0.725}],"disableManualControl","manualControlActive"],
        MopDockCleanManualTrigger:["startCleaning","stopCleaning"],MopDockDryManualTrigger:["startDrying","stopDrying"],
        AutoEmptyDockManualTrigger:["triggerAutoEmpty"]
    };
    for(const [key,c] of Object.entries(caps)){
        if(["WifiConfigurationCapability","DuststreamingCapability","MapResetCapability"].includes(key))continue;
        const k=key.replace(/Capability$/,"");
        const props=data.properties[key]??{};
        const signature=JSON.stringify([first,c.constructor.name,props,c.newOrder,c.piid,c.presets,con===c?models[name].resets:null,c.quirks?.map(q=>q.id)]);
        if(seen.has(signature)){
            // Exercise live raw fan/water use and ordering on each individual model.
            if(["MapSegmentation","ZoneCleaning"].includes(k))await run(key,...cases[k][0]);
            if(k==="WaterUsageControl")await run(key,"selectPreset",c.getPresets()[0]);
            continue;
        }
        seen.add(signature);
        let calls=cases[k];
        if(c.getPresets)calls=["getPresets",...c.getPresets().map(p=>["selectPreset",p]),["selectPreset","invalid"]];
        if(c.isEnabled)calls=["isEnabled","enable","disable"];
        if(k==="ConsumableMonitoring")calls=["getConsumables",...props.availableConsumables.map(p=>["resetConsumable",p.type,p.subType]),["resetConsumable","unknown","x"]];
        if(k==="Quirks"){
            calls=["getQuirks"];
            for(const q of c.quirks)if(!quirks.has(q.id)){
                quirks.add(q.id);
                for(const v of q.options)calls.push(["setQuirkValue",q.id,v]);
            }
        }
        for(const [property,method] of Object.entries({supportedModes:"Mode",supportedIntervals:"Interval",supportedDurations:"Duration",supportedRoutes:"Route",supportedTemperatures:"Temperature"})){
            if(props[property])calls=["get"+method,...props[property].map(v=>["set"+method,v])];
        }
        if(k==="MapSegmentMaterialControl")calls=props.supportedMaterials.map(v=>["setMaterial",one,v]);
        assert.ok(calls,key);
        for(const call of calls)await run(key,...(Array.isArray(call)?call:[call]));
    }
    if(name.includes("X40Ultra")){
        values["4.37"]=3;
        values["4.50"]="[]";
        await run("QuirksCapability","getQuirks");
        for(const state of ["fail","idle","success","unknown","bad"]){
            values["7.3"]=state==="bad"?"invalid":JSON.stringify({state});
            await run("VoicePackManagementCapability","getVoicePackOperationStatus");
        }
        for(const key of ["CleanRouteControlCapability","MopDockMopWashTemperatureControlCapability"]){
            await run(key,key.startsWith("Clean")?"getRoute":"getTemperature");
        }
    }
    if(first||name.includes("D9Valetudo")){
        editResponse=1;await run("MapSegmentEditCapability","joinSegments",one,two);
        editResponse=5;await run("MapSegmentEditCapability","splitSegment",one,points.pA,points.pB);
        editResponse=6;await run("MapSegmentEditCapability","splitSegment",one,points.pA,points.pB);
        for(const code of [10,11,13]){
            editResponse=code;
            await run("CombinedVirtualRestrictionsCapability","setVirtualRestrictions",{virtualWalls:[],restrictedZones:[]});
        }
        editResponse=0;await run("MapResetCapability","reset");
    }
}
function frame(type){
    const header=Buffer.alloc(27);
    header[4]=type.charCodeAt(0);
    header.writeInt16LE(50,17);header.writeInt16LE(4,19);header.writeInt16LE(4,21);
    return require("node:zlib").deflateSync(Buffer.concat([header,Buffer.alloc(16,1),Buffer.from('{"curid":"42","suw":6}')])).toString("base64url");
}
const seen=new Set(),quirks=new Set();
Math.random=()=>0.456;
(async()=>{
    for(const [name,C] of Object.entries(robots))if(name.startsWith("Dreame"))await collect(name,C);
    record("../src/dreame/models.json",models);
    record("dreame-frames.json",{iframe:frame("I"),pframe:frame("P")});
    record("dreame.json",vectors);
    console.log(Object.keys(models).length,"models,",Object.values(vectors).flatMap(v=>v.commands).length,"commands,",quirks.size,"quirks");
})();
