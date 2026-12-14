import {root} from "../original.mjs";
import {pathToFileURL} from "node:url";
import assert from "node:assert/strict";
import {createServer} from "node:http";
import {readFileSync,writeFileSync} from "node:fs";
import {once} from "node:events";
import {setTimeout as sleep} from "node:timers/promises";
import {mount,find,waitFor,click,fill,route} from "./environment.mjs";
import {installCanvas} from "./canvas.mjs";
import {reference,request} from "./controls-reference.mjs";

const profile=process.argv[2]??"dashboard";
const attributes="/robot/state/attributes",map="/robot/state/map";
const cap=name=>"/robot/capabilities/"+name+"Capability";
const standard=cap("ManualControl"),high=cap("HighResolutionManualControl");
const fan=cap("FanSpeedControl"),water=cap("WaterUsageControl"),mode=cap("OperationModeControl");
const clean=cap("MopDockCleanManualTrigger"),dry=cap("MopDockDryManualTrigger"),empty=cap("AutoEmptyDockManualTrigger");
const stats=cap("CurrentStatistics");
const profiles={
    dashboard:["BasicControl","FanSpeedControl","WaterUsageControl","OperationModeControl","AutoEmptyDockManualTrigger","MopDockDryManualTrigger","MopDockCleanManualTrigger","CurrentStatistics","Locate"],
    standard:["ManualControl","AutoEmptyDockManualTrigger"],
    high:["ManualControl","HighResolutionManualControl","Duststreaming"],
    unsupported:[],
    concurrent:["BasicControl","OperationModeControl","FanSpeedControl","MopDockCleanManualTrigger"],
    layout:["BasicControl","FanSpeedControl","MopDockDryManualTrigger"],
    video:["HighResolutionManualControl","Duststreaming"],
    feedback:["FanSpeedControl","MopDockCleanManualTrigger","AutoEmptyDockManualTrigger","CurrentStatistics"],
    errors:["BasicControl","WaterUsageControl","CurrentStatistics","ManualControl"]
};
const status={__class:"StatusStateAttribute",value:"docked",flag:"none"};
const mop={__class:"AttachmentStateAttribute",type:"mop",attached:true};
const dock={__class:"DockStatusStateAttribute",value:"idle"};
const preset=(type,value)=>({__class:"PresetSelectionStateAttribute",type,value});
const fanLevel=preset("fan_speed","custom"),waterLevel=preset("water_grade","medium"),operation=preset("operation_mode","vacuum_then_mop");
const data={
    "/robot/capabilities":profiles[profile].map(c=>c+"Capability"),
    "/valetudo":{embedded:false,welcomeDialogDismissed:true},
    "/robot":{modelDetails:{supportedAttachments:profile==="dashboard"?["mop","dustbin"]:[],
        supportedDockComponents:["dustbag","detergent","water_tank_dirty","water_tank_clean"]}},
    "/events":[],
    [map]:{metaData:{version:2,nonce:"test"},pixelSize:5,size:{x:100,y:100},entities:[],layers:[]},
    [attributes]:[status,mop,...(profile==="standard"?[]:[dock]),fanLevel,waterLevel,operation,
        {__class:"AttachmentStateAttribute",type:"dustbin",attached:false},
        ...[20,60,60.5].map(level=>({__class:"BatteryStateAttribute",level})),
        ...[["water_tank_clean","ok"],["water_tank_dirty","full"],["dustbag","missing"]].map(([type,value])=>({__class:"DockComponentStateAttribute",type,value}))],
    [fan+"/presets"]:["high","turbo","off","min","medium","max","low","custom"],
    [water+"/presets"]:["high","medium","min","off","low","max"],
    [mode+"/presets"]:["mop","vacuum_then_mop","vacuum","vacuum_and_mop"],
    [stats]:[{type:"area",value:12345},{type:"time",value:90061},{type:"count",value:4}],
    [standard]:{enabled:false},[high]:{enabled:false},
    [standard+"/properties"]:{supportedMovementCommands:["forward","rotate_clockwise","rotate_counterclockwise"]},
    "/valetudo/config/duststreaming":{enabled:true},
    [cap("Duststreaming")+"/properties"]:{width:640,height:480,duststreamerInstalled:profile==="video"}
};
const original=profile==="dashboard"?reference(data):undefined;
const calls=[],writes=[],unknown=[];
let stream,delay=0,active=0,maxActive=0,fail="",stall="";
const count=path=>calls.filter(c=>c===path).length;
const publish=()=>stream.write("event: StateAttributesUpdated\ndata: "+JSON.stringify(data[attributes])+"\n\n");
const videoPath=cap("Duststreaming")+"/stream";
let connected=false,browserPage;
let releaseSnapshot;
const oldSnapshot=new Promise(resolve=>{releaseSnapshot=resolve});
const server=createServer(async(req,res)=>{
    if(req.url==="/")return res.end(readFileSync("target/assets/index.html"));
    const path=req.url.slice("/api/v2".length);
    calls.push(path);
    if(path===videoPath){
        if(count(path)===1){res.writeHead(503);return res.end()}
        res.setHeader("Content-Type","video/mp2t");
        const video=readFileSync("tests/camera.mpegts");
        connected=true;
        const interval=setInterval(()=>res.write(video),35);
        res.on("close",()=>{clearInterval(interval);connected=false});
        return;
    }
    if(path.endsWith("/sse")){
        res.setHeader("Content-Type","text/event-stream");
        res.write("retry: 100\n\n");
        if(path===attributes+"/sse")stream=res;
        return;
    }
    if(req.method==="PUT"){
        let raw="";
        for await(const part of req)raw+=part;
        const body=JSON.parse(raw);
        writes.push([path,body]);
        if(path===fail){res.writeHead(409);return res.end("Synthetic <b>conflict</b>")}
        active++;
        maxActive=Math.max(active,maxActive);
        if(delay)await sleep(delay);
        if(path!==stall){
            if(path===high||path===standard){
                if(body.action!=="move")data[path].enabled=body.action==="enable";
            }else if(path===clean||path===dry)dock.value=body.action==="stop"?"idle":path===clean?"cleaning":"drying";
            else if(path===fan+"/preset")fanLevel.value=body.name;
            else if(path===water+"/preset")waterLevel.value=body.name;
            else if(path===mode+"/preset")operation.value=body.name;
        }
        active--;
        return res.end();
    }
    if(profile==="concurrent" && path===attributes && count(path)===2){
        const snapshot=JSON.stringify(data[path]);
        await oldSnapshot;
        return res.end(snapshot);
    }
    if(!(path in data)){unknown.push(path);res.writeHead(404);return res.end()}
    if(profile==="errors"&&[water+"/presets",stats,standard+"/properties"].includes(path)){
        res.writeHead(500);return res.end()
    }
    res.setHeader("Content-Type","application/json");
    res.end(JSON.stringify(data[path]));
});
const all=(selector,root=document)=>Array.from(root.querySelectorAll(selector));
const act=name=>click('[data-action="'+name+'"]');
const last=()=>writes.at(-1);
const busy=id=>find("#"+id+"-card").getAttribute("aria-busy")==="true";
const button=capability=>'[data-cap="'+capability+'"]';
const sendKey=(type,key,target=window)=>target.dispatchEvent(new window.KeyboardEvent(type,{key,bubbles:true,cancelable:true}));
const down=k=>sendKey("keydown",k),up=k=>sendKey("keyup",k);
const pointer=(selector,type,x=100,y=100,id=1)=>find(selector).dispatchEvent(new window.PointerEvent(type,{pointerId:id,clientX:x,clientY:y,bubbles:true,cancelable:true}));
const commit=id=>find("#"+id).dispatchEvent(new window.Event("change",{bubbles:true}));
async function compare(method,...args){
    const expected=await request(method,...args);
    await waitFor(()=>last()?.[0]===expected[0] && last()[1].action===expected[1].action);
    assert.deepEqual(last(),expected);
}
function compareCards(){
    const root=original();
    const old=all(".MuiPaper-root",root).filter(e=>!e.parentElement.closest(".MuiPaper-root"));
    const current=all("#commands,.control-card");
    assert.equal(current.length,old.length);
    const compact=node=>node.textContent.replace(/\s/g,"");
    for(let i=0;i<old.length;i++){
        assert.equal(compact(current[i]),compact(old[i]),"Card "+i);
        const buttons=all("button",old[i]);
        if(buttons.length){
            const actual=all("button:not(.card-toggle):not(.mark)",current[i]);
            assert.deepEqual(actual.map(b=>b.disabled),buttons.map(b=>b.disabled));
        }
        const slider=old[i].querySelector("input[type=range]");
        if(slider){
            const actual=current[i].querySelector("input[type=range]");
            assert.equal(actual.value,slider.value);
            assert.equal(actual.max,slider.max);
            const paths=all(".MuiSlider-markLabel path",old[i]).map(p=>p.getAttribute("d"));
            assert.equal(paths.length,Number(actual.max)+1);
            const symbols=readFileSync("web/icons.svg","utf8");
            assert.deepEqual(all(".mark use",current[i]).map(use=>{
                const symbol=use.getAttribute("href").split("#")[1];
                return symbols.split('id="'+symbol+'"')[1].split('d="')[1].split('"')[0];
            }),paths);
        }
    }
}
async function dashboard(){
    await waitFor(()=>find("#fan_speed")&&find("#operation_mode")&&find("#water_grade")&&find("#dock-tiles")&&find("#current-stats strong")&&stream);
    compareCards();
    assert.deepEqual(all(".batteries div").map(e=>e.getAttribute("style")),["red","yellow","green"].map(c=>"color:var(--"+c+")"));
    assert.deepEqual(all("#attachments button").map(b=>b.getAttribute("aria-pressed")),["true","false"]);
    assert.equal(find("#dock-tiles").hidden,false);
    assert.match(find(".components strong").getAttribute("style"),/red/);
    await act("components");
    assert.equal(find("#dock-tiles").hidden,true);
    for(const state of ["cleaning","paused","error","idle","returning","moving","manual_control","docked"]){
        status.value=state;
        status.flag=state==="paused"?"resumable":"none";
        publish();
        await waitFor(()=>find("#status").textContent===state);
        if(state==="paused")assert.equal(find("[data-action=start]").title,"Resume");
        assert.equal(find("#dock-tiles").hidden,true);
        await act("components");
        compareCards();
        await act("components");
    }
    for(const [state,action] of [["idle","start"],["cleaning","pause"],["paused","stop"],["idle","home"]]){
        status.value=state;publish();
        await waitFor(()=>find("#status").textContent===state);
        const n=count(attributes);
        delay=80;
        await act(action);
        assert.ok(all("#commands button").every(b=>b.disabled));
        await compare("sendBasicControlCommand",action);
        await waitFor(()=>count(attributes)>n && !find("#commands").disabled);
    }
    delay=0;
    fail=cap("BasicControl");
    await act("start");
    await waitFor(()=>find("#snacks").textContent.includes("Synthetic <b>conflict</b>"));
    assert.equal(find("#snacks b"),null);
    assert.equal(find("[data-action=start]").disabled,false);
    fail="";
    for(const [id,path,index,name,label] of [
        ["fan_speed",fan,6,"turbo","Turbo"],["operation_mode",mode,1,"vacuum_and_mop","Vacuum & Mop"],["water_grade",water,2,"low","Low"]
    ]){
        const header="#"+id+"-card .card-toggle";
        await click(header);
        assert.equal(find(header).getAttribute("aria-expanded"),"true");
        const n=writes.length;
        if(id==="operation_mode")await click("#"+id+"-body [data-index='1']");
        else{
            fill(id,String(index));
            assert.equal(writes.length,n);
            assert.ok(busy(id));
            const slider=find("#"+id);
            publish();await sleep(30);
            assert.equal(slider,find("#"+id));
            assert.equal(slider.value,String(index));
            commit(id);
        }
        await compare("updatePresetSelection",path.split("/").at(-1),name);
        await waitFor(()=>!busy(id));
        assert.equal(find("#"+id+"-label").textContent,label);
        commit(id);await sleep(25);
        assert.equal(writes.length,n+1);
        await click(header);
    }
    status.value="docked";mop.attached=false;publish();
    await waitFor(()=>!find(button("AutoEmptyDockManualTrigger")).disabled);
    assert.ok(find(button("MopDockCleanManualTrigger")).disabled);
    assert.ok(find(button("MopDockDryManualTrigger")).disabled);
    const before=count(attributes);
    await click(button("AutoEmptyDockManualTrigger"));
    await compare("sendAutoEmptyDockManualTriggerCommand");
    assert.equal(count(attributes),before);
    mop.attached=true;publish();
    for(const [name,state] of [["Clean","cleaning"],["Dry","drying"]]){
        const key="MopDock"+name+"ManualTrigger";
        for(const command of ["start","stop"]){
            await click(button(key));
            await compare("send"+key+"Command",command);
            await waitFor(()=>!busy("dock")&&find("#dock .overline").textContent===(command==="start"?state:"idle"));
            assert.equal(find(button(key)).textContent,command==="start"?"Stop":name);
        }
    }
    data[attributes].push({...dock});publish();
    await waitFor(()=>find("#dock .error"));
    data[attributes].pop();
    data[attributes]=data[attributes].filter(a=>a.__class!=="AttachmentStateAttribute");publish();
    await waitFor(()=>find("#attachments").textContent==="No attachments found");
    await route("/options/robot");
    await act("locate");
    await compare("sendLocateCommand");
}
async function manual(){
    const highRes=profile==="high";
    const path=highRes?high:standard;
    if(profile==="standard"){
        await waitFor(()=>find(button("AutoEmptyDockManualTrigger")));
        assert.equal(find("#dock .overline").textContent,"idle");
        assert.equal(all(".dock-actions button").length,1);
        assert.equal(find("#commands"),null);
    }
    await act("menu");
    await click("#nav a[href='#/robot/manual_control']");
    await waitFor(()=>find("#manual")&&!find("#manual").hidden);
    assert.equal(document.title,"Valetudo - Manual control");
    assert.equal(find("#manual-toggle").checked,false);
    assert.ok(find("#stick").disabled);
    assert.equal(count(standard+"/properties"),highRes?0:1);
    if(highRes){
        await waitFor(()=>find("#manual-camera svg"));
        assert.equal(count(standard),0);
        assert.equal(find("#joystick").hidden,false);
    }else assert.equal(find("#dpad").hidden,false);
    pointer("#forward","pointerdown");await sleep(30);
    assert.equal(writes.length,0);
    await click("#manual-toggle");
    const method=highRes?"sendHighResolutionManualControlInteraction":"sendManualControlInteraction";
    await compare(method,{action:"enable"});
    await waitFor(()=>!find("#stick").disabled);
    assert.equal(find("#manual-toggle").checked,true);
    if(highRes){
        pointer("#stick","pointerdown");
        pointer("#stick","pointermove",160,20);
        await compare(method,{action:"move",vector:{velocity:0.8,angle:72}});
        pointer("#stick","pointerup",100,100,2);
        await waitFor(()=>writes.length>=3);
        assert.deepEqual(last(),[high,{action:"move",vector:{velocity:0.8,angle:72}}]);
        pointer("#stick","pointercancel");
        await waitFor(()=>last()[1].vector?.velocity===0);
        await compare(method,{action:"move",vector:{velocity:0,angle:0}});
        await click("#mode-dpad");
    }
    for(const [dir,velocity,angle,command] of [["forward",1,0,"forward"],["backward",-1,0,"backward"],["rotate_left",0,-120,"rotate_counterclockwise"],["rotate_right",0,120,"rotate_clockwise"]]){
        const n=writes.length;
        pointer("#"+dir,"pointerdown");
        if(highRes||dir!=="backward")await waitFor(()=>writes.length>n);
        else await sleep(280);
        pointer("body","pointerup");
        if(highRes){
            await waitFor(()=>writes.length===n+2);
            assert.deepEqual(writes[n],[path,{action:"move",vector:{velocity,angle}}]);
            assert.deepEqual(last(),[path,{action:"move",vector:{velocity:0,angle:0}}]);
        }else if(dir==="backward")assert.equal(writes.length,n);
        else await compare(method,{action:"move",movementCommand:command});
    }
    await click("#mode-keyboard");
    const n=writes.length;
    sendKey("keydown","w",find("#manual-toggle"));await sleep(25);
    assert.equal(writes.length,n);
    down("ArrowUp");down("D");
    await waitFor(()=>writes.length>=n+2);
    assert.ok(find("#key-w").classList.contains("active"));
    if(highRes){
        const {velocity,angle}=last()[1].vector;
        assert.ok(Math.abs(velocity-1/Math.sqrt(2))<1e-9);
        assert.ok(Math.abs(angle-120/Math.sqrt(2))<1e-9);
        assert.ok(find("#key-d").classList.contains("active"));
    }else assert.equal(last()[1].movementCommand,"forward");
    window.dispatchEvent(new window.Event("blur"));
    assert.equal(find("kbd.active"),null);
    await sleep(50);
    if(highRes){
        delay=630;
        const start=writes.length;
        down("a");await sleep(300);down("w");await sleep(230);up("a");up("w");
        await waitFor(()=>writes.length>=start+2);
        assert.deepEqual(last(),[high,{action:"move",vector:{velocity:0,angle:0}}]);
        assert.equal(maxActive,1);
        delay=0;
        await waitFor(()=>active===0);
        assert.equal(writes.length,start+2);
    }
    down("w");
    await sleep(50);
    Object.defineProperty(document,"hidden",{configurable:true,value:true});
    document.dispatchEvent(new window.Event("visibilitychange"));
    const hidden=writes.length;
    await sleep(300);
    assert.equal(writes.length,hidden);
    assert.equal(find("kbd.active"),null);
    delete document.hidden;
    document.dispatchEvent(new window.Event("visibilitychange"));
    down("a");await sleep(50);
    await click("#mode-joystick");
    if(highRes)await waitFor(()=>last()[1].vector.angle===0);
    const stopped=writes.length;
    await sleep(300);
    assert.equal(writes.length,stopped);
    await click("#manual-toggle");
    await compare(method,{action:"disable"});
    await waitFor(()=>find("#stick").disabled && !find("#manual-toggle").checked);
    await click("#mode-keyboard");
    for(const key of ["ArrowUp","ArrowUp","ArrowDown","ArrowDown","ArrowLeft","ArrowRight","ArrowLeft","ArrowRight","b","a","Enter"])down(key);
    assert.ok(find("#konami"));
    await act("close-konami");
    assert.equal(find("#konami"),null);
    await click("#manual-toggle");
    await waitFor(()=>!find("#stick").disabled);
    down("w");await sleep(50);
    await route("/");
    const left=writes.length;
    await sleep(350);
    assert.equal(writes.length,left);
}
async function feedback(){
    await waitFor(()=>find("#fan_speed")&&find(button("MopDockCleanManualTrigger")));
    stall=fan+"/preset";
    await click("#fan_speed-card .card-toggle");
    fill("fan_speed","3");commit("fan_speed");
    await waitFor(()=>last()?.[0]===stall);
    stall=clean;
    await click(button("MopDockCleanManualTrigger"));
    await waitFor(()=>last()?.[0]===stall && !find(button("AutoEmptyDockManualTrigger")).disabled);
    assert.ok(busy("dock"));
    assert.ok(find(button("MopDockCleanManualTrigger")).disabled);
    assert.ok(busy("fan_speed"));
    await waitFor(()=>!busy("fan_speed"),6000);
    assert.equal(find("#fan_speed").value,"0");
    assert.equal(find("#fan_speed-label").textContent,"Custom");
    assert.ok(busy("dock"));
    await waitFor(()=>!busy("dock"),21500);
    assert.ok(!find(button("MopDockCleanManualTrigger")).disabled);
    await waitFor(()=>count(stats)>=2,7000);
}
async function errors(){
    await waitFor(()=>find("#water_grade-body .error")&&find("#current-stats .error"),9000);
    assert.ok(!find("[data-action=start]").disabled);
    await route("/robot/manual_control");
    await waitFor(()=>find("#manual")&&!find("#manual").hidden,9000);
    assert.equal(find("#manual-error").hidden,false);
    data[standard].enabled=true;
    await waitFor(()=>find("#manual-toggle").checked,12500);
}
async function concurrent(){
    await waitFor(()=>stream&&find("#fan_speed")&&find("#operation_mode")&&find("#dock-state"));
    // The first post-command GET is held until a second command has
    // refreshed the cache and the robot has published an even newer event.
    await act("start");
    await waitFor(()=>count(attributes)===2);
    assert.ok(find("#basic-start").disabled);
    await click("#fan_speed-card .card-toggle");
    await click("#fan_speed-body [title=Turbo]");
    await waitFor(()=>find("#fan_speed-label").textContent==="Turbo");
    status.value="cleaning";
    publish();
    await waitFor(()=>find("#status").textContent==="cleaning");
    assert.ok(find("#basic-pause").disabled);
    releaseSnapshot();
    await waitFor(()=>!find("#basic-pause").disabled);
    assert.equal(find("#status").textContent,"cleaning");
    assert.equal(find("#fan_speed-label").textContent,"Turbo");
    assert.equal(writes.length,2);
    // A failed write leaves the slider waiting for independent robot feedback.
    fail=mode+"/preset";
    await click("#operation_mode-card .card-toggle");
    await click("#operation_mode-body [title=Vacuum]");
    await waitFor(()=>find("#snacks").textContent.includes("OperationModeControlCapability"));
    assert.ok(busy("operation_mode"));
    operation.value="mop";
    publish();
    await waitFor(()=>!busy("operation_mode"));
    assert.equal(find("#operation_mode").value,"3");
    fail="";
    // Disconnect a slider during an in-flight write and then restore it.
    delay=160;
    await click("#fan_speed-body [title=High]");
    const full=data[attributes];
    data[attributes]=full.filter(a=>a!==fanLevel);
    publish();
    await waitFor(()=>find("#fan_speed-body .error"));
    await waitFor(()=>!busy("fan_speed"));
    data[attributes]=full;
    publish();
    await waitFor(()=>find("#fan_speed-label").textContent==="High");
    assert.equal(find("#fan_speed").value,"4");
}
async function layout(){
    await waitFor(()=>find("#dock-state")&&find("#fan_speed"));
    const sheet=document.createElement("style");
    sheet.textContent=readFileSync("target/assets/shell.css","utf8");
    document.head.appendChild(sheet);
    const style=s=>window.getComputedStyle(find(s));
    const viewport=async (width,height=800)=>{
        browserPage.setViewport({width,height});
        await sleep(20);
    };
    await viewport(1536);
    assert.equal(style("#controls").flexBasis,"calc(25% + 1px)");
    await viewport(1200);
    assert.equal(style("#bar").height,"64px");
    assert.equal(style("#controls").flexBasis,"calc(100% / 3 + 1px)");
    assert.equal(style("#mobile").display,"none");
    assert.equal(style(".map").display,"grid");
    assert.notEqual(style("#controls").display,"none");
    await viewport(749,360);
    assert.equal(style("#mobile").display,"flex");
    assert.equal(style("#bar").height,"48px");
    await viewport(375);
    assert.equal(style("#bar").height,"56px");
    assert.equal(style("#mobile").display,"flex");
    assert.equal(style("#mobile").height,"68px");
    assert.equal(style("#controls").display,"none");
    await act("mobile");
    assert.equal(style(".map").display,"none");
    assert.notEqual(style("#controls").display,"none");
    assert.equal(style(".dashboard").display,"grid");
    assert.equal(style("#controls").getPropertyValue("grid-row"),"2");
    assert.equal(style("#mobile").getPropertyValue("grid-row"),"3");
    await viewport(320,568);
    assert.equal(parseFloat(style("#mobile img").minWidth),0);
    assert.equal(style("#bar h1").lineHeight,"1.1");
    assert.equal(style("#controls").overflowY || style("#controls").overflow,"auto");
    assert.equal(find("#mobile").getAttribute("aria-expanded"),"true");
    await click("#fan_speed-card .card-toggle");
    assert.equal(find("#fan_speed-body").hidden,false);
    const button=find("#basic-start");
    const dryButton=find('[data-cap=MopDockDryManualTrigger]');
    status.flag="resumable";
    publish();
    await waitFor(()=>find("#basic-start").title==="Resume");
    assert.equal(button,find("#basic-start"));
    assert.equal(dryButton,find('[data-cap=MopDockDryManualTrigger]'));
    await act("mobile");
    assert.equal(style(".map").display,"grid");
    await viewport(750);
    assert.equal(style("#mobile").display,"none");
    assert.equal(find("#fan_speed-body").hidden,false);
}
async function video(){
    await route("/robot/manual_control");
    await waitFor(()=>find("#manual-camera canvas")&&count(videoPath)===1);
    const canvas=find("#manual-camera canvas");
    const ctx=canvas.getContext("2d");
    await waitFor(()=>ctx.getImageData(0,1,1,1).data[0]===191);
    assert.equal(canvas.width,640);
    await waitFor(()=>canvas.width===96 && canvas.height===64,4500);
    assert.equal(count(videoPath),2);
    await waitFor(()=>ctx.getImageData(0,1,1,1).data[0]===0);
    await waitFor(()=>ctx.getImageData(0,1,1,1).data[0]>0);
    // Compare a complete unobscured row of the actual Wasm canvas
    // with the original decoder on the same repeated test sequence.
    const {MPEG1Video,TSDemuxer,Canvas2DRenderer}=await import(pathToFileURL(root+"/node_modules/jsmpeg/dist/index.js"));
    const decoder=new MPEG1Video({decodeFirstFrame:false});
    const ts=new TSDemuxer();
    let row;
    decoder.connect({
        enabled:true,
        resize(width,height){this.width=width;this.height=height},
        render(y,cb,cr){
            const rgba=new Uint8ClampedArray(96*64*4).fill(255);
            Canvas2DRenderer.prototype.YCbCrToRGBA.call(this,y,cb,cr,rgba);
            row=rgba.slice(96*4*41,96*4*42);
        }
    });
    ts.connect(0xe0,decoder);
    ts.write(new Uint8Array(readFileSync("tests/camera.mpegts")));
    while(decoder.decode()){}
    await waitFor(()=>ctx.getImageData(0,41,96,1).data.every((x,i)=>x===row[i]));
    const bytes=ctx.getImageData(0,41,96,1).data;
    assert.deepEqual([...bytes],[...row]);
    assert.equal(count(videoPath),2);
    assert.deepEqual(writes,[]);
    writeFileSync("target/video-recovery.json",JSON.stringify({
        firstResponse:503,requests:count(videoPath),writes:writes.length,
        row:41,original:[...row],rust:[...bytes]
    }));
    await route("/");
    await waitFor(()=>!connected);
    assert.equal(canvas.isConnected,false);
}
async function unsupported(){
    assert.equal(find("#commands,.preset,#dock-card,#attachments-card,#current-stats-card"),null);
    assert.equal(find("#nav a[href='#/robot/manual_control']"),null);
    await route("/robot/manual_control");
    await waitFor(()=>find(".manual .error"));
    assert.equal(calls.filter(c=>c.startsWith("/robot/capabilities/")).length,0);
    assert.equal(writes.length,0);
}
server.listen(0,"127.0.0.1");
await once(server,"listening");
try{
    await mount("http://127.0.0.1:"+server.address().port+"/","light",(w,page)=>{
        browserPage=page;
        globalThis.PointerEvent=w.PointerEvent;
        installCanvas(w,{width:800,height:600,dpr:1,left:0,top:64});
    });
    await waitFor(()=>find("#status")&&find("#controls[data-info-ready]"));
    await ({dashboard,standard:manual,high:manual,video,layout,concurrent,unsupported,feedback,errors})[profile]();
    assert.deepEqual(unknown,[]);
    console.log("controls",profile,"passed",calls.length,"API requests",writes.length,"writes");
}catch(e){console.error(e,calls,writes);process.exitCode=1}
finally{server.close();server.closeAllConnections();process.exit(process.exitCode??0)}
