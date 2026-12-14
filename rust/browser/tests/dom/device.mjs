// Real loopback requests from the generated Wasm application.
import assert from "node:assert/strict";
import {once} from "node:events";
import {createServer} from "node:http";
import {readFileSync,writeFileSync} from "node:fs";
import {setTimeout as sleep} from "node:timers/promises";
import {mount,find,waitFor,click,fill,route} from "./environment.mjs";
import {installCanvas} from "./canvas.mjs";
import {deviceReference,request} from "./controls-reference.mjs";

const scenario=process.argv[2]??"full";
const cap=name=>"/robot/capabilities/"+name+"Capability";
const switches=[
    ["KeyLock","KeyLockState","KeyLockEnable"],
    ["CollisionAvoidantNavigationControl","CollisionAvoidantNavigationControl","CollisionAvoidantNavigationControlState"],
    ["FloorMaterialDirectionAwareNavigationControl","FloorMaterialDirectionAwareNavigationControl","FloorMaterialDirectionAwareNavigationControlState"],
    ["CarpetModeControl","CarpetModeState","CarpetModeEnable"],
    ["MopExtensionControl","MopExtensionControl","MopExtensionControlState"],
    ["MopTwistControl","MopTwistControl","MopTwistControlState"],
    ["MopExtensionFurnitureLegHandlingControl","MopExtensionFurnitureLegHandlingControl","MopExtensionFurnitureLegHandlingControlState"],
    ["ObstacleAvoidanceControl","ObstacleAvoidanceControl","ObstacleAvoidanceControlState"],
    ["PetObstacleAvoidanceControl","PetObstacleAvoidanceControl","PetObstacleAvoidanceControlState"],
    ["ObstacleImages","ObstacleImages","ObstacleImagesState"],
    ["CameraLightControl","CameraLightControl","CameraLightControlState"],
    ["MopDockMopAutoDryingControl","MopDockMopAutoDryingControl","MopDockMopAutoDryingControlState"]
];
const choices=[
    ["CleanRouteControl","CleanRoute","route","supportedRoutes",["deep","quick","normal","intensive"]],
    ["CarpetSensorModeControl","CarpetSensorMode","mode","supportedModes",["off","lift","avoid"]],
    ["AutoEmptyDockAutoEmptyIntervalControl","AutoEmptyDockAutoEmptyInterval","interval","supportedIntervals",["normal","off","infrequent","frequent"]],
    ["AutoEmptyDockAutoEmptyDurationControl","AutoEmptyDockAutoEmptyDuration","duration","supportedDurations",["medium","long","auto","short"]],
    ["MopDockMopWashTemperatureControl","MopDockMopWashTemperature","temperature","supportedTemperatures",["boiling","scalding","cold","hot","warm"]],
    ["MopDockMopDryingTimeControl","MopDockMopDryingTime","duration","supportedDurations",["5h","quiet","4h","cold","3h","2h"]]
];
const profiles={
    full:[...switches.map(x=>x[0]),...choices.map(x=>x[0]),"DoNotDisturb","SpeakerTest","SpeakerVolumeControl","VoicePackManagement","Quirks","TotalStatistics","ConsumableMonitoring","MapSnapshot","Locate"],
    limited:["SpeakerVolumeControl","MopTwistControl","Duststreaming"],
    errors:["VoicePackManagement","Quirks","KeyLock","CarpetSensorModeControl","ConsumableMonitoring","MapSnapshot","DoNotDisturb","SpeakerTest","SpeakerVolumeControl"],
    video:["Duststreaming"],
    snapshot:["MapSnapshot"],
    unavailable:["Duststreaming"],
    polling:["TotalStatistics","ConsumableMonitoring"],
    maintenance:["ConsumableMonitoring"],
    resets:["ConsumableMonitoring"],
    feedback:["SpeakerTest","SpeakerVolumeControl","KeyLock","CarpetSensorModeControl"],
    invalidVideo:["Duststreaming"],
    directVideo:["Duststreaming"],
    consent:["Duststreaming"],
    empty:[]
};
const map="/robot/state/map";
const supplies=cap("ConsumableMonitoring"),quirks=cap("Quirks"),voice=cap("VoicePackManagement"),dnd=cap("DoNotDisturb"),speaker=cap("SpeakerVolumeControl"),maps=cap("MapSnapshot"),stats=cap("TotalStatistics");
const camera=cap("Duststreaming");
const data={
    "/robot/capabilities":profiles[scenario].map(c=>c+"Capability"),
    "/valetudo":{embedded:false,welcomeDialogDismissed:true},
    "/events":[],
    "/robot":{modelDetails:{}},
    "/robot/state/attributes":[],
    [map]:{metaData:{version:2,nonce:"test"},pixelSize:5,size:{x:100,y:100},entities:[],layers:[]},
    [maps]:[{id:"0",timestamp:"2023-02-04T03:04:05.000Z"},{id:"A <b>&\""}],
    [supplies+"/properties"]:{availableConsumables:[
        {type:"brush",subType:"side_left",unit:"minutes",maxValue:3000},
        {type:"brush",subType:"side_right",unit:"percent"},
        {type:"filter",unit:"percent"},
        {type:"mop",subType:"none",unit:"minutes"},
        {type:"cleaning",subType:"sensor",unit:"minutes",maxValue:50}
    ]},
    [supplies]:[
        {type:"brush",subType:"side_right",remaining:{unit:"percent",value:0}},
        {type:"brush",subType:"side_left",remaining:{unit:"minutes",value:1501}},
        {type:"filter",remaining:{unit:"percent",value:73}},
        {type:"mop",subType:"none",remaining:{unit:"minutes",value:5}}
    ],
    [stats]:[{type:"count",value:1024},{type:"area",value:700000},{type:"time",value:90061}],
    [speaker]:{volume:41},
    [dnd]:{__class:"ValetudoDNDConfiguration",metaData:{vendor:"sample"},enabled:false,start:{hour:23,minute:55},end:{hour:7,minute:5}},
    [voice]:{currentLanguage:"EN",operationStatus:{type:"idle"}},
    [quirks]:[
        {id:"z",title:"Zed",description:"Another option",options:["1","2"],value:"1"},
        {id:"id \" <x>",title:"Alpha & <b>test</b>",description:"<img src=x>",options:["off","on & <ok>"],value:"off"}
    ],
    "/valetudo/config/duststreaming":{enabled:scenario!=="limited"},
    [camera+"/properties"]:{width:640,height:480,duststreamerInstalled:scenario!=="unavailable"}
};
for(const [i,[name]] of switches.entries())data[cap(name)]={enabled:i%2===0};
for(const [name,,field,property,values] of choices){
    data[cap(name)]={[field]:values[0]};
    data[cap(name)+"/properties"]={[property]:values};
}
Object.assign(data[cap("CleanRouteControl")+"/properties"],{mopOnly:["deep","intensive"],oneTime:["quick"]});
if(scenario==="consent"){
    data["/valetudo/config/duststreaming"].enabled=false;
    data[camera+"/properties"].duststreamerInstalled=false;
    data["/valetudo/config/customizations"]={friendlyName:"Test"};
    data["/updater/config"]={updateProvider:"github"};
    data["/system/runtime/info"]={execPath:"/test/valetudo"};
}
if(scenario==="invalidVideo")data[camera+"/properties"].width=0;
if(scenario==="maintenance"){
    data["/events"]=[
        {id:"part",__class:"ConsumableDepletedValetudoEvent",type:"brush",subType:"side_right",processed:false},
        {id:"bad",__class:"ConsumableDepletedValetudoEvent",type:"filter",processed:false}
    ];
}
if(scenario==="errors"){
    data[quirks]=[];
    data[cap("CarpetSensorModeControl")+"/properties"]={supportedModes:[]};
    data[supplies+"/properties"].availableConsumables.push({type:"../invalid"});
    data[maps]=[];
}
const reads=[],writes=[],unknown=[];
let browserPage,reject="",stall="",delay=0,connections=0,comparisons=0,voiceTick=0;
const count=p=>reads.filter(path=>path===p).length;
const server=createServer(async(req,res)=>{
    if(req.url==="/lab/")return res.end(readFileSync("target/assets/index.html"));
    assert.ok(req.url.startsWith("/lab/api/v2/"),req.url);
    const path=req.url.slice("/lab/api/v2".length);
    if(path.endsWith("/sse")){
        res.setHeader("Content-Type","text/event-stream");
        return res.write("retry: 100\n\n");
    }
    const name=path.split("/")[3];
    if(name && path.startsWith("/robot/capabilities/") && !data["/robot/capabilities"].includes(name))unknown.push(path);
    if(req.method==="PUT"){
        let raw="";
        for await(const chunk of req)raw+=chunk;
        assert.equal(req.headers["content-type"],"application/json");
        const body=JSON.parse(raw);
        writes.push([path,body]);
        if(delay)await sleep(delay);
        if(path===reject){res.writeHead(409);return res.end("Robot rejected <b>edit</b>")}
        if(path==="/valetudo/config/duststreaming"){
            data[path]=body;
            return res.end();
        }
        if(path===stall)return res.end();
        if(path==="/events/part/interact"){
            data["/events"][0].processed=true;
            data[supplies][0].remaining.value=100;
        }else if(path===quirks){
            data[quirks].find(q=>q.id===body.id).value=body.value;
            res.writeHead(204);
        }else if(path===speaker)data[speaker].volume=body.value;
        else if(path===cap("SpeakerTest"))res.writeHead(204);
        else if(path===dnd)data[dnd]=body;
        else if(path===voice){
            voiceTick=1;
            data[voice].operationStatus={type:"downloading",progress:0};
        }else if(path===maps)data[map].metaData.nonce="restored";
        else if(path.startsWith(supplies+"/")){
            const [type,subType]=path.slice(supplies.length+1).split("/");
            data[supplies].find(c=>c.type===type && c.subType===subType).remaining.value=100;
        }else if(switches.some(([key])=>cap(key)===path))data[path].enabled=body.action==="enable";
        else if(choices.some(([key])=>cap(key)===path))data[path]=body;
        else unknown.push(path);
        return res.end();
    }
    reads.push(path);
    if(scenario==="directVideo" && path===camera+"/properties" && count(path)===1)await sleep(400);
    if(path===camera+"/stream"){
        connections++;
        res.setHeader("Content-Type","video/mp2t");
        const bytes=readFileSync("tests/camera.mpegts");
        const send=setInterval(()=>res.write(bytes),32);
        res.on("close",()=>{clearInterval(send);connections--});
        return;
    }
    if(path===voice && voiceTick){
        if(voiceTick===2)data[voice].operationStatus={type:"installing",progress:67};
        if(voiceTick===3){
            data[voice]={currentLanguage:"VA",operationStatus:{type:"idle"}};
            voiceTick=0;
        }else voiceTick++;
    }
    if(!(path in data)){unknown.push(path);res.writeHead(404);return res.end()}
    res.setHeader("Content-Type","application/json");
    res.end(JSON.stringify(data[path]));
});
const all=(selector,root=document)=>Array.from(root.querySelectorAll(selector));
const act=name=>click('[data-action="'+name+'"]');
const commit=element=>element.dispatchEvent(new window.Event("change",{bubbles:true}));
const choose=(s,v)=>{const e=find(s);e.value=v;commit(e)};
const ready=()=>waitFor(()=>find(".device-panel")&&!find(".device-panel[disabled],.device-panel .skeleton"));
async function compare(method,...args){
    const expected=await request(method,...args);
    await waitFor(()=>writes.at(-1)?.[0]===expected[0]);
    assert.deepEqual(writes.at(-1),expected);
    comparisons++;
    await ready();
}
async function options(oracle){
    await ready();
    const actual=all("#page [data-toggle],#page [data-choice]");
    assert.equal(actual.length,18);
    assert.equal(oracle.items.length,actual.length);
    for(const [i,input] of actual.entries()){
        const original=oracle.items[i];
        assert.equal(input.getAttribute("aria-label"),original.primaryLabel);
        assert.equal(input.closest(".row").querySelector("small").textContent,original.secondaryLabel);
        assert.ok(oracle.menu.textContent.includes(original.primaryLabel));
        if(original.options){
            assert.deepEqual(all("option",input).map(o=>({value:o.value,label:o.textContent})),original.options);
            assert.equal(input.value,original.currentValue.value);
        }else assert.equal(input.checked,original.value);
    }
    assert.deepEqual(all(".device-group").map(e=>e.textContent),["General","Behavior","Perception","Dock","Misc"]);
    for(const [name,,method] of switches){
        const key="[data-toggle="+name+"]";
        const expected=!find(key).checked;
        await click(key);
        await compare("send"+method,expected);
        assert.equal(find(key).checked,expected);
        assert.equal(count(cap(name)),2);
    }
    for(const [name,hook,field,,values] of choices){
        const key="[data-choice="+name+"]";
        choose(key,values[1]);
        await compare("send"+hook,{[field]:values[1]});
        assert.equal(find(key).value,values[1]);
        assert.equal(count(cap(name)),2);
        assert.equal(count(cap(name)+"/properties"),1);
    }
    const bad=find("[data-choice=CarpetSensorModeControl]");
    bad.insertAdjacentHTML("beforeend","<option value=detach>Detach Mop</option>");
    const before=writes.length;
    choose("[data-choice=CarpetSensorModeControl]","detach");
    await sleep(60);
    assert.equal(writes.length,before);
}
async function system(){
    await route("/options/robot/system");
    await ready();
    assert.equal(find("#volume").value,"41");
    const before=writes.length;
    fill("volume","76");
    assert.equal(find("#level").textContent,"76");
    assert.equal(writes.length,before);
    commit(find("#volume"));
    await compare("sendSpeakerVolume",76);
    await act("device-sound");
    await compare("sendSpeakerTestCommand");
    const local=({hour,minute})=>{
        const date=new Date();
        date.setUTCHours(hour,minute,0,0);
        return date.toTimeString().slice(0,5);
    };
    const utc=(hour,minute)=>{
        const date=new Date();
        date.setHours(hour,minute,0,0);
        return {hour:date.getUTCHours(),minute:date.getUTCMinutes()};
    };
    assert.ok(find("#dnd-start").disabled);
    assert.equal(find("#dnd-start").value,local(data[dnd].start));
    assert.equal(find("#dnd-end").value,local(data[dnd].end));
    assert.equal(find("#dnd-utc").textContent,"UTC: 23:55 — 07:05");
    await click("#dnd-enabled");
    assert.ok(!find("#dnd-start").disabled);
    fill("dnd-start","");
    assert.ok(find("#dnd-apply").disabled);
    fill("dnd-start","21:48");
    fill("dnd-end","04:07");
    const expected={...data[dnd],enabled:true,start:utc(21,48),end:utc(4,7)};
    const fmt=t=>[t.hour,t.minute].map(n=>String(n).padStart(2,"0")).join(":");
    assert.equal(find("#dnd-utc").textContent,"UTC: "+fmt(expected.start)+" — "+fmt(expected.end));
    await click("#dnd-apply");
    await compare("sendDoNotDisturbConfiguration",expected);
    assert.equal(find("#dnd-start").value,"21:48");
    await click("[data-panel=DoNotDisturb]");
    assert.match(find("#modal").textContent,/browser timezone/);
    await act("cancel");
    const voiceBefore=writes.length;
    fill("voice-url","javascript:invalid");
    await act("device-voice");
    assert.equal(writes.length,voiceBefore);
    assert.match(find("#snacks").textContent,/HTTPS/);
    const url="http://127.0.0.1/voice?x=1&another=2";
    fill("voice-url",url);
    fill("voice-language","VA");
    fill("voice-hash","a&b");
    await act("device-voice");
    await compare("sendVoicePackManagementCommand",{action:"download",url,language:"VA",hash:"a&b"});
    assert.ok(find("#voice-url").disabled);
    assert.ok(!find("#device-VoicePackManagement progress").hasAttribute("value"));
    await waitFor(()=>find("#device-VoicePackManagement progress")?.getAttribute("value")==="67");
    await waitFor(()=>find("#device-VoicePackManagement").textContent.includes("Current language: VA"));
    assert.equal(find("#voice-hash").value,"a&b");
    assert.equal(find("#voice-url").value,url);
    assert.ok(!find("#voice-language").disabled);
    const n=count(voice);
    await sleep(1100);
    assert.equal(count(voice),n);
}
async function vendor(){
    await route("/options/robot/quirks");
    await ready();
    assert.deepEqual(all(".quirk h2").map(h=>h.textContent),["Alpha & <b>test</b>","Zed"]);
    assert.equal(find(".quirk img,.quirk b"),null);
    const q=data[quirks][1];
    choose("[data-quirk]",q.options[1]);
    await compare("sendSetQuirkValueCommand",{id:q.id,value:q.options[1]});
    assert.equal(find("[data-quirk]").value,q.options[1]);
    assert.equal(count(quirks),2);
    data[quirks][1].description="Changed by firmware";
    await act("device-refresh");
    await waitFor(()=>find(".quirk small")?.textContent==="Changed by firmware");
    const before=writes.length;
    find("[data-quirk]").insertAdjacentHTML("beforeend","<option value=no>no</option>");
    choose("[data-quirk]","no");
    await sleep(50);
    assert.equal(writes.length,before);
}
async function consumables(oracle){
    await route("/robot/consumables");
    await ready();
    const rows=all("#device-ConsumableMonitoring .row");
    assert.equal(rows.length,5);
    for(const [i,row] of rows.entries()){
        const item=all(".MuiListItem-root",oracle.consumables)[i];
        assert.equal(row.textContent,item.textContent);
        assert.equal(row.querySelector("progress")?.getAttribute("value"),item.querySelector("[role=progressbar]")?.getAttribute("aria-valuenow"));
    }
    const reset="[data-part='brush/side_right']";
    assert.ok(find(reset).classList.contains("warning"));
    await click(reset);
    assert.match(find("#modal").textContent,/Right Brush/);
    const before=writes.length;
    await act("cancel");
    assert.equal(writes.length,before);
    await click(reset);
    await act("device-reset-confirm");
    await compare("sendConsumableReset",{type:"brush",subType:"side_right"});
    assert.equal(find(reset).closest(".row").querySelector("progress").value,100);
    assert.ok(!find(reset).classList.contains("warning"));
    await click("[data-part=filter]");
    await act("device-reset-confirm");
    await compare("sendConsumableReset",{type:"filter"});
    assert.equal(count(supplies),3);
    assert.equal(count(supplies+"/properties"),1);
}
async function statistics(oracle){
    await route("/robot/total_statistics");
    await ready();
    assert.deepEqual(all("#page .total small").map(e=>e.textContent),["Total Time","Total Area","Total Count"]);
    for(const text of all("#page .device-card p,#page .device-card strong,#page .award text")){
        assert.ok(oracle.statistics.textContent.includes(text.textContent),text.textContent);
    }
    for(const {type,value} of data[stats]){
        await click("[data-stat="+type+"]");
        const cards=all("#modal .device-card");
        const awards=oracle.achievements[type].slice().reverse();
        assert.equal(cards.length,awards.length);
        for(const [i,{title,description,value:threshold}] of awards.entries()){
            const earned=value>=threshold;
            assert.equal(cards[i].querySelector("text").textContent,earned?title:"?");
            assert.equal(cards[i].querySelector("p").textContent,earned?description:"Not yet achieved");
            if(earned)assert.ok(cards[i].textContent.includes(oracle.statValue({type,value:threshold})));
            else assert.equal(cards[i].querySelector("small"),null);
        }
        await act("cancel");
    }
}
async function snapshots(){
    assert.ok(find("#nav a[href='#/options/map_management']"));
    await route("/options/map_management");
    await ready();
    assert.equal(all("[data-snapshot]").length,2);
    assert.equal(find("#device-MapSnapshot b"),null);
    const before=writes.length;
    await act("device-restore");
    assert.match(find("#modal").textContent,/2023-02-04/);
    await act("cancel");
    assert.equal(writes.length,before);
    await act("device-restore");
    const initial=count(map);
    await act("device-restore-confirm");
    await ready();
    await waitFor(()=>count(map)>initial);
    assert.deepEqual(writes.at(-1),[maps,{action:"restore",id:"0"}]);
    assert.equal(count(maps),2);
    await click("#page .row:nth-child(2) [data-action=device-restore]");
    assert.equal(find("#modal b"),null);
    await act("device-restore-confirm");
    await ready();
    assert.deepEqual(writes.at(-1),[maps,{action:"restore",id:data[maps][1].id}]);
    const written=writes.length;
    await act("device-restore");
    find("#modal [data-snapshot]").setAttribute("data-snapshot","9");
    await act("device-restore-confirm");
    assert.equal(writes.length,written);
    assert.match(find("#modal .alerts").textContent,/unavailable/);
    await act("cancel");
}
async function full(){
    const oracle=deviceReference(data,switches,choices);
    await options(oracle);
    await system();
    await vendor();
    await consumables(oracle);
    await statistics(oracle);
    await snapshots();
}
async function limited(){
    await ready();
    assert.equal(all("[data-toggle]").length,1);
    assert.match(find("#page").textContent,/Twist the robot to mop closer/);
    await route("/options/robot/system");
    assert.equal(find("#volume,[data-action=device-sound]"),null);
    await route("/robot/camera");
    await waitFor(()=>window.location.hash==="#/");
    assert.equal(count(camera+"/properties"),0);
    assert.equal(count(speaker),0);
}
async function empty(){
    for(const path of ["/robot/consumables","/robot/total_statistics","/options/robot/quirks","/options/robot/system"]){
        await route(path);
        await waitFor(()=>find("#page").textContent.includes("does not support"));
        assert.equal(find(".device-panel"),null);
    }
    assert.equal(reads.filter(p=>p.startsWith("/robot/capabilities/")).length,0);
    assert.equal(writes.length,0);
}
async function video(){
    const sheet=document.createElement("style");
    sheet.textContent=readFileSync("target/assets/shell.css","utf8");
    document.head.appendChild(sheet);
    const style=()=>window.getComputedStyle(find("#camera-viewer"));
    browserPage.setViewport({width:1200,height:800});
    await route("/robot/camera");
    const key="#camera-viewer";
    if(scenario==="unavailable"){
        await waitFor(()=>find(key+" svg"));
        assert.equal(count(camera+"/stream"),0);
    }else{
        await waitFor(()=>find(key+" canvas")?.width===96);
        assert.equal(connections,1);
    }
    await click(key);
    assert.equal(find(key).getAttribute("data-size"),"fullscreen");
    assert.equal(style().position,"fixed");
    window.dispatchEvent(new window.KeyboardEvent("keydown",{key:"Escape"}));
    assert.equal(find(key).getAttribute("data-size"),"small");
    await click(key);
    await click(key);
    assert.equal(find(key).getAttribute("data-size"),"small");
    if(scenario==="video"){
        assert.equal(count(camera+"/stream"),1);
        await route("/options/map_management/spectator");
        await waitFor(()=>find(key+" canvas")?.width===96 && connections===1);
        for(const size of ["medium","large","xlarge","fullscreen"]){
            await click(key);
            assert.equal(find(key).getAttribute("data-size"),size);
            await sleep(80);
        }
        window.dispatchEvent(new window.KeyboardEvent("keydown",{key:"Escape"}));
        assert.equal(find(key).getAttribute("data-size"),"small");
        assert.equal(count(camera+"/stream"),2);
        assert.equal(style().position,"absolute");
        browserPage.setViewport({width:375,height:800});
        await sleep(80);
        assert.equal(window.getComputedStyle(find(".spectator")).flexDirection,"column");
        assert.equal(style().position,"relative");
        await click(key);
        assert.equal(find(key).getAttribute("data-size"),"small");
        assert.equal(count(camera+"/stream"),2);
    }
    await route("/options/robot");
    await waitFor(()=>connections===0);
}
// Optional long scenario. Let real browser timers fire at production intervals.
async function polling(){
    await route("/robot/total_statistics");
    await ready();
    assert.equal(count(stats),1);
    data[stats][0].value=1337;
    await sleep(57000);
    assert.equal(count(stats),1);
    await waitFor(()=>find("#page").textContent.includes("1337"),10000);
    assert.equal(count(stats),2);
    await route("/robot/consumables");
    await ready();
    assert.equal(count(supplies),1);
    data[supplies][2].remaining.value=57;
    await sleep(297000);
    assert.equal(count(supplies),1);
    await waitFor(()=>find("#page").textContent.includes("Remaining: 57 %"),10000);
    assert.equal(count(supplies),2);
    assert.equal(count(stats),2);
    assert.equal(count(supplies+"/properties"),1);
}
server.listen(0,"127.0.0.1");
await once(server,"listening");
try{
    const base="http://127.0.0.1:"+server.address().port+"/lab/";
    const initial=scenario==="directVideo"?"#/robot/camera":"#/options/robot";
    await mount(base+initial,"light",(w,page)=>{
        browserPage=page;
        installCanvas(w,{width:800,height:600,dpr:1,left:0,top:64});
    });
    if(scenario!=="directVideo")await waitFor(()=>find(".heading")?.textContent.includes("Robot Options"));
    await ({full,limited,empty,polling,consent,directVideo,maintenance,resets,feedback,invalidVideo,video,unavailable:video,snapshot:snapshots,errors})[scenario]();
    assert.deepEqual(unknown,[]);
    if(["directVideo","consent","polling"].includes(scenario)){
        writeFileSync("target/"+scenario+".json",JSON.stringify({
            reads:reads.length,writes:writes.length,comparisons,streams:count(camera+"/stream"),
            statistics:count(stats),maintenance:count(supplies)
        }));
    }
    console.log("device",scenario,"passed",reads.length,"reads",writes.length,"writes",comparisons,"original request comparisons");
}catch(e){console.error(e,reads,writes);process.exitCode=1}
finally{server.close();server.closeAllConnections();process.exit(process.exitCode??0)}

async function errors(){
    await ready();
    assert.match(find("#device-CarpetSensorModeControl").textContent,/No available options/);
    data[cap("CarpetSensorModeControl")+"/properties"]={supportedModes:["lift","off"]};
    await click("#device-CarpetSensorModeControl [data-action=device-refresh]");
    await ready();
    assert.equal(find("[data-choice=CarpetSensorModeControl]").value,"off");
    reject=cap("KeyLock");
    await click("[data-toggle=KeyLock]");
    await waitFor(()=>find("#snacks").textContent.includes("Robot rejected"));
    assert.equal(find("#snacks b"),null);
    assert.ok(find("[data-toggle=KeyLock]").checked);
    reject="";
    await route("/robot/consumables");
    await ready();
    assert.match(find("#page").textContent,/Invalid consumable/);
    assert.equal(find("[data-part]"),null);
    data[supplies+"/properties"].availableConsumables.pop();
    await click("#device-ConsumableMonitoring [data-action=device-refresh]");
    await ready();
    assert.equal(all("#page [data-part]").length,5);
    await route("/options/map_management");
    await ready();
    assert.match(find("#page").textContent,/No saved maps/);
    await route("/options/robot/quirks");
    await ready();
    assert.match(find("#page").textContent,/No quirks/);
    data[voice].operationStatus={type:"error"};
    await route("/options/robot/system");
    await ready();
    assert.match(find("#page").textContent,/Error installing/);
    reject=dnd;
    await click("#dnd-enabled");
    fill("dnd-start","14:01");
    await click("#dnd-apply");
    await ready();
    assert.equal(find("#dnd-start").value,"14:01");
    reject="";
    delay=250;
    await click("#dnd-apply");
    assert.ok(find("#device-DoNotDisturb").disabled);
    await route("/options/robot");
    await sleep(350);
    assert.equal(find("#dnd-start"),null);
    assert.ok(find("[data-toggle=KeyLock]"));
}

async function resets(){
    await route("/robot/consumables");
    await ready();
    const part="[data-part='brush/side_right']";
    const filter="[data-part=filter]";
    delay=350;
    await click(part);
    assert.equal(find("#modal [autofocus]").textContent,"Yes");
    await act("device-reset-confirm");
    assert.equal(find(part).disabled,true);
    assert.ok(find(part).querySelector("[role=progressbar]"));
    assert.equal(find(filter).disabled,false);
    await click(filter);
    await act("device-reset-confirm");
    await waitFor(()=>!find(part).disabled&&!find(filter).disabled);
    assert.equal(find(part).closest(".row").querySelector("progress").value,100);
    assert.equal(find(filter).closest(".row").querySelector("progress").value,100);
    assert.deepEqual(writes,[
        await request("sendConsumableReset",{type:"brush",subType:"side_right"}),
        await request("sendConsumableReset",{type:"filter"})
    ]);
    comparisons+=2;
    delay=0;
    reject=supplies+"/filter";
    await click(filter);
    await act("device-reset-confirm");
    await waitFor(()=>find("#snacks").textContent.includes("Robot rejected"));
    assert.match(find("#snacks").textContent,/sending command to ConsumableMonitoringCapability/);
    assert.equal(find("#snacks b"),null);
    assert.equal(find(filter).disabled,false);
}
async function maintenance(){
    await route("/robot/consumables");
    await ready();
    assert.ok(find("[data-part='brush/side_right']").classList.contains("warning"));
    await act("events");
    assert.equal(find("#events em").textContent,"Right Brush");
    assert.match(find("#events").textContent,/without type/);
    assert.equal(all("#events [data-response=reset]").length,1);
    await click("#events [data-response=reset]");
    await waitFor(()=>find("#events [data-response=reset]").disabled);
    assert.deepEqual(writes,[["/events/part/interact",{interaction:"reset"}]]);
    await act("events-close");
    await waitFor(()=>!find("[data-part='brush/side_right']").classList.contains("warning"));
    assert.equal(count(supplies),2);
    assert.equal(count(supplies+"/properties"),1);
}
async function feedback(){
    await ready();
    const key=cap("KeyLock"),mode=cap("CarpetSensorModeControl");
    data[mode].mode="avoid";
    document.dispatchEvent(new window.Event("visibilitychange"));
    await waitFor(()=>find("[data-choice=CarpetSensorModeControl]").value==="avoid");
    assert.equal(count(key),1);
    assert.equal(count(mode),2);
    assert.equal(count(mode+"/properties"),1);
    await route("/options/robot/system");
    await ready();
    stall=speaker;
    fill("volume","77");
    commit(find("#volume"));
    await compare("sendSpeakerVolume",77);
    assert.equal(find("#volume").value,"77");
    await waitFor(()=>find("#volume").value==="41",6000);
    await route("/options/robot");
    await ready();
    assert.equal(count(key),1);
    assert.equal(count(mode),3);
    assert.equal(count(mode+"/properties"),1);
}
async function invalidVideo(){
    await route("/robot/camera");
    await waitFor(()=>find(".camera-view .error"));
    assert.equal(count(camera+"/stream"),0);
    data[camera+"/properties"].width=640;
    await act("retry");
    await waitFor(()=>find("#camera-viewer canvas")?.width===96);
    await route("/options/robot");
    await waitFor(()=>connections===0);
}

async function consent(){
    await route("/options/valetudo");
    await act("camera");
    assert.equal(find("#consent").textContent,"I understand (60s)");
    window.dispatchEvent(new window.Event("blur"));
    await sleep(2100);
    assert.equal(find("#consent").textContent,"I understand (60s)");
    assert.ok(find("#consent").disabled);
    window.dispatchEvent(new window.Event("focus"));
    await waitFor(()=>find("#consent").textContent==="I understand (59s)");
    assert.equal(writes.length,0);
    await waitFor(()=>!find("#consent").disabled,66000);
    await click("#consent");
    await waitFor(()=>find("#modal[open]")?.textContent.includes("/test/duststreamer"));
    assert.deepEqual(writes.at(-1),await request("sendDuststreamingConfiguration",{enabled:true}));
    comparisons++;
    assert.ok(find("#nav a[href='#/robot/camera']"));
    await act("cancel");
    await act("camera");
    assert.match(find("#modal").textContent,/delete the duststreamer/);
    await act("camera-disable");
    await waitFor(()=>!find("#nav a[href='#/robot/camera']"));
    assert.deepEqual(writes.at(-1),await request("sendDuststreamingConfiguration",{enabled:false}));
    comparisons++;
    assert.equal(count(camera+"/stream"),0);
}

async function directVideo(){
    await waitFor(()=>count(camera+"/properties")===1);
    assert.equal(window.location.hash,"#/robot/camera");
    await route("/options/robot");
    await sleep(500);
    assert.equal(count(camera+"/stream"),0);
    assert.equal(find("#camera-viewer"),null);
    await route("/robot/camera");
    await waitFor(()=>find("#camera-viewer canvas")?.width===96);
    assert.equal(count(camera+"/stream"),1);
    assert.equal(count(camera+"/properties"),1);
    await route("/options/robot");
    await waitFor(()=>connections===0);
}
