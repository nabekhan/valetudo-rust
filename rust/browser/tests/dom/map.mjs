// Run with target/assets as cwd, so the module worker resolves ./valetudo.js.
import {mount,find,waitFor,route,click} from "./environment.mjs";
import {installCanvas} from "./canvas.mjs";
import {createServer} from "node:http";
import {readFileSync} from "node:fs";
import {once} from "node:events";
import {setTimeout as sleep} from "node:timers/promises";
import assert from "node:assert/strict";
import Worker from "./worker.mjs";
import {checkEdits} from "./edit.mjs";
import {compare,matches,reference} from "./map-reference.mjs";

const limited=process.argv[2]==="limited";
const statusFailure=process.argv[2]==="statusFailure";
let statusAttempts=0;
const useWorker=!statusFailure && !limited && process.argv[2]!=="local";
const box={width:880,height:660,left:24,top:64,dpr:1};
const mapPath="/robot/state/map";
const attrs="/robot/state/attributes";
const caps="/robot/capabilities";
function layer(type,x,y,w,h,metaData={}){
    const axis=(min,n)=>({min,max:min+n-1,avg:min+(n-1)/2,mid:min+(n-1)/2});
    return {type,metaData:{area:w*h*25,...metaData},pixels:[],
        compressedPixels:Array.from({length:h},(_,i)=>[x,y+i,w]).flat(),
        dimensions:{x:axis(x,w),y:axis(y,h),pixelCount:w*h}};
}
function entity(type,points,metaData={}){
    return {type,points:points.map(n=>n*5),metaData};
}
const raw={
    metaData:{version:2,nonce:"one"},pixelSize:5,size:{x:500,y:400},
    layers:[
        layer("wall",15,55,2,10),
        layer("segment",10,10,23,24,{name:"Kitchen",segmentId:"1",active:true}),
        layer("segment",35,10,21,24,{name:"Hall",segmentId:"2",material:"wood_vertical"}),
        layer("floor",10,10,81,61),
    ],
    entities:[
        entity("robot_position",[74,60],{angle:90}),entity("charger_location",[84,60]),
        entity("obstacle",[65,17],{label:"cable <b>",id:"a/b"}),
        entity("go_to_target",[54,62]),entity("path",[15,39,35,39,35,49]),
        entity("predicted_path",[35,49,45,49]),entity("virtual_wall",[13,45,26,46]),
        entity("active_zone",[60,25,73,25,73,35,60,35]),
        entity("no_go_area",[74,12,85,12,85,20,74,20]),
        entity("no_mop_area",[75,25,85,25,85,35,75,35]),
        entity("carpet",[19,53,31,52,31,59,25,63,19,62]),
        entity("ramp",[38,55,47,55,47,66,38,66]),
        entity("curtain",[60,40,86,40]),entity("threshold",[60,47,86,47]),
    ]
};
const data={
    [caps]:["BasicControl","MapSegmentation","ZoneCleaning","GoToLocation","MapSegmentEdit","MapSegmentRename","MapSegmentMaterialControl","MappingPass","PersistentMapControl","MapReset","MapAnnotations","CombinedVirtualRestrictions","ObstacleImages","Duststreaming"].map(s=>s+"Capability"),
    [caps+"/MapSegmentationCapability/properties"]:{customOrderSupport:true,iterationCount:{max:3}},
    [caps+"/ZoneCleaningCapability/properties"]:{iterationCount:{max:2},zoneCount:{max:2}},
    [caps+"/MapSegmentMaterialControlCapability/properties"]:{supportedMaterials:["generic","tile","wood_vertical"]},
    [caps+"/CombinedVirtualRestrictionsCapability/properties"]:{supportedRestrictedZoneTypes:["regular","mop"]},
    [caps+"/MapAnnotationsCapability/properties"]:{supportedAnnotationTypes:["threshold","curtain","ramp"]},
    [caps+"/PersistentMapControlCapability"]:{enabled:true},
    [caps+"/ObstacleImagesCapability/properties"]:{dimensions:{width:320,height:240}},
    "/valetudo":{systemId:"synthetic",embedded:false,welcomeDialogDismissed:true},
    "/valetudo/config/duststreaming":{enabled:true},
    [caps+"/DuststreamingCapability/properties"]:{width:640,height:480,duststreamerInstalled:false},
    "/robot":{modelName:"Synthetic"},"/events":[],
    [attrs]:[{__class:"StatusStateAttribute",value:"docked"}],
    [mapPath]:raw,
};
let propertyFailures=0;
if(limited){
    data[caps]=["ZoneCleaning","MapSegmentRename","CombinedVirtualRestrictions","MapAnnotations"].map(s=>s+"Capability");
    data[caps+"/ZoneCleaningCapability/properties"]={iterationCount:{max:1},zoneCount:{max:1}};
    data[caps+"/CombinedVirtualRestrictionsCapability/properties"]={supportedRestrictedZoneTypes:["regular"]};
    data[caps+"/MapAnnotationsCapability/properties"]={supportedAnnotationTypes:["threshold"]};
    raw.layers[1].metaData.name="Kitchen <b>&</b>";
    box.dpr=2;
}
const streams=new Map(),unknown=[],commands=[];
const edits=[],response={status:200,delay:0};
const server=createServer(async(req,res)=>{
    if(req.url==="/test/"){
        res.setHeader("Content-Type","text/html");
        return res.end(readFileSync("index.html"));
    }
    const key=req.url.slice("/test/api/v2".length);
    if(key.endsWith("/sse")){
        const path=key.slice(0,-4);
        res.setHeader("Content-Type","text/event-stream");
        res.write("retry: 100\n\n");
        streams.set(path,res);
        res.on("close",()=>{if(streams.get(path)===res)streams.delete(path)});
        return;
    }
    if(key===caps+"/BasicControlCapability" && req.method==="PUT"){
        let body="";
        for await(const part of req)body+=part;
        commands.push(JSON.parse(body));
        return res.end();
    }
    if(req.method==="PUT"&&data[caps].includes(key.slice(caps.length+1))&&key.startsWith(caps+"/")){
        let body="";
        for await(const part of req)body+=part;
        const payload=JSON.parse(body);
        edits.push({cap:key.slice(caps.length+1),body:payload});
        if(key.endsWith("PersistentMapControlCapability"))data[key].enabled=payload.action==="enable";
        if(response.delay)await sleep(response.delay);
        res.writeHead(response.status);
        return res.end(response.status>=400?"Map command rejected":"");
    }
    if(limited && key===caps+"/ZoneCleaningCapability/properties" && propertyFailures<4){
        propertyFailures++;
        res.writeHead(503);
        return res.end();
    }
    if(statusFailure && key===attrs){
        statusAttempts++;
        res.writeHead(503);
        return res.end();
    }
    if(key in data && req.method==="GET"){
        res.setHeader("Content-Type","application/json");
        return res.end(JSON.stringify(data[key]));
    }
    unknown.push(req.url);
    res.writeHead(404);res.end();
});
server.listen(0,"127.0.0.1");
await once(server,"listening");
function publish(next){
    data[mapPath]=next;
    assert.ok(streams.get(mapPath)?.write("event: MapUpdated\ndata: "+JSON.stringify(next)+"\n\n"));
}
const canvas=()=>find("#map");
const pixel=(x,y)=>Array.from(canvas().getContext("2d").getImageData(x,y,1,1).data);
const blank=[0,0,0,0];
const floor=[0,118,255,255];
const wall=[51,51,51,255];
function mouse(type,x,y,button=0){
    const evt=new window.MouseEvent(type,{button,clientX:x+box.left,clientY:y+box.top,cancelable:true});
    assert.equal(canvas().dispatchEvent(evt),false);
}
function touch(type,...points){
    const changedTouches=points.map(([identifier,x,y])=>new window.Touch({identifier,target:canvas(),clientX:x+box.left,clientY:y+box.top}));
    const evt=new window.TouchEvent(type,{changedTouches,cancelable:true});
    assert.equal(canvas().dispatchEvent(evt),false);
}
function wheel(x,y,deltaY){
    const evt=new window.WheelEvent("wheel",{deltaY,cancelable:true});
    Object.assign(evt,{offsetX:x,offsetY:y});
    assert.equal(canvas().dispatchEvent(evt),false);
}
async function workerTest(){
    const worker=new Worker("./valetudo.js",{type:"module"});
    try{
        async function paint(request){
            const response=new Promise((resolve,reject)=>{
                const timer=setTimeout(()=>reject(Error("No worker response")),3000);
                worker.onmessage=evt=>{clearTimeout(timer);resolve(evt.data)};
                worker.onerror=reject;
            });
            worker.postMessage(request);
            const [meta,rgba,hits]=await response;
            const header=JSON.parse(meta);
            assert.deepEqual(header,{left:10,top:10,width:81,height:61,ids:["1","2"]});
            assert.equal(rgba.length,81*61*4);
            assert.equal(hits.length,81*61);
            assert.equal(hits[0],1);
            assert.equal(hits[25],2);
            assert.equal(hits[45*81+5],0);
            return Array.from(rgba.slice(-4));
        }
        assert.deepEqual(await paint([JSON.stringify(raw),false,"[]"]),floor);
        assert.deepEqual(await paint([null,true,"[]"]),[0,94,204,255]);
        assert.deepEqual(await paint([null,false,'["1"]']),[0,71,153,255]);
    }finally{worker.terminate()}
}
const frames=async()=>{await new Promise(r=>window.requestAnimationFrame(r));await new Promise(r=>window.requestAnimationFrame(r))};
function replacement(nonce,x){
    const next=structuredClone(raw);
    next.metaData.nonce=nonce;
    next.entities[0]=entity("robot_position",[x,60],{angle:135});
    next.entities[4]=entity("path",[15,39,35,39,35,49,x,60]);
    next.layers[0]=layer("wall",x,53,2,2);
    return next;
}
async function navigateMap(view){
    const old=canvas();
    await route("/options/map_management/"+view);
    await waitFor(()=>canvas()!==old && canvas() && !canvas().hasAttribute("aria-busy") && !find("#map-error").textContent);
    await frames();
    assert.equal(old.isConnected,false);
    assert.equal(old.dispatchEvent(new window.MouseEvent("mousedown",{cancelable:true})),true);
}
async function limitedProfile(){
    const sel=name=>'[data-action="edit-'+name+'"]';
    await waitFor(()=>find(sel("retry")),12000);
    assert.equal(propertyFailures,4);
    assert.match(find("#map-panel").textContent,/Error loading ZoneCleaningCapability properties/);
    await click(sel("retry"));
    await waitFor(()=>find(sel("zone")));
    const css=document.createElement("style");
    css.textContent=readFileSync("shell.css","utf8");
    document.head.appendChild(css);
    const style=s=>window.getComputedStyle(find(s));
    assert.equal(style("#map-panel").pointerEvents,"none");
    assert.equal(style(sel("zone")).pointerEvents,"auto");
    assert.equal(style(".map-actions").position,"absolute");
    assert.equal(find(sel("modes")).textContent,"Zones");
    assert.equal(find(sel("iterations")),null);
    await click(sel("modes"));
    assert.deepEqual([...document.querySelectorAll("[data-mode]")].map(e=>e.dataset.mode),["zones"]);
    await click('[data-mode="zones"]');
    await click(sel("zone"));
    await frames();
    assert.ok(find(sel("zone")).disabled);
    await compare(raw,canvas(),{scale:20,x:-120,y:-140,drafts:[["Zone",35,25,65,55,true]]});
    touch("touchstart",[2,440,330]);
    touch("touchmove",[2,450,330]);
    touch("touchmove",[2,470,350]);
    touch("touchend",[2,470,350]);
    await frames();
    await compare(raw,canvas(),{scale:20,x:-120,y:-140,drafts:[["Zone",38,27,68,57,true]]});
    await click(sel("run"));
    await waitFor(()=>!find(sel("clear")));
    assert.deepEqual(edits.shift(),{cap:"ZoneCleaningCapability",body:{action:"clean",iterations:1,zones:[
        {points:{pA:{x:190,y:135},pB:{x:340,y:135},pC:{x:340,y:285},pD:{x:190,y:285}}}
    ]}});
    await navigateMap("segments");
    mouse("mousedown",75,65);mouse("mouseup",75,65);
    await click(sel("rename"));
    assert.equal(find("#segment-name").value,"Kitchen <b>&</b>");
    assert.equal(find("#modal b"),null);
    await click('[data-action="cancel"]');
    for(const missing of ["join","cut","material"]){
        assert.equal(find(sel(missing)),null);
    }
    for(const [view,allowed,hidden] of [
        ["virtual_restrictions",["wall","no-go"],["no-mop"]],
        ["annotations",["threshold"],["curtain","ramp"]]
    ]){
        await navigateMap(view);
        await click(sel("add"));
        for(const name of allowed)assert.ok(find(sel(name)),name);
        for(const name of hidden)assert.equal(find(sel(name)),null,name);
    }
    assert.deepEqual(edits,[]);
    console.log("Limited capabilities, recovery, HiDPI touch and escaped names passed");
}
async function run(){
    let browserPage;
    const hash=statusFailure?"#/options/map_management/segments":"";
    await mount("http://127.0.0.1:"+server.address().port+"/test/"+hash,"light",(w,page)=>{
        browserPage=page;
        if(limited)w.localStorage.setItem("live-map-mode","goto");
        installCanvas(w,box);
        if(useWorker)globalThis.Worker=Worker;
    });
    if(statusFailure){
        await waitFor(()=>canvas() && streams.has(attrs) && streams.has(mapPath) && statusAttempts>=1);
        await sleep(200);
        assert.equal(canvas().getAttribute("aria-busy"),"true");
        assert.equal(find("#map-panel").textContent,"");
        await waitFor(()=>find("#map-error").textContent==="No robot status",10000);
        assert.equal(statusAttempts,4);
        assert.equal(find("#map-panel").textContent,"");
        // The first reference render loads TypeScript classes and images.
        // Keep it outside the one-second attribute cache window under test.
        const options={editor:"segments"};
        const expected=await reference(raw,box,options);
        status("docked");
        await waitFor(()=>!find("#map-error").textContent && pixel(830,590)[2]===255);
        await frames();
        assert.equal(canvas().width,box.width);
        assert.equal(canvas().height,box.height);
        await compare(raw,canvas(),options,expected);
        await navigateMap("robot_coverage");
        await waitFor(()=>pixel(680,530)[0]>150);
        await compare(raw,canvas(),{coverage:true});
        assert.equal(statusAttempts,4);
        return;
    }
    await waitFor(()=>canvas() && !canvas().hasAttribute("aria-busy") && !find("#map-error").textContent && streams.has(mapPath));
    if(limited){
        await limitedProfile();
        return;
    }
    await waitFor(()=>pixel(680,530)[0]>150);
    assert.equal(canvas().width,880);
    assert.equal(canvas().height,660);
    assert.deepEqual(pixel(10,10),blank);
    assert.deepEqual(pixel(95,500),wall);
    assert.deepEqual(pixel(830,590),floor);
    await compare(raw,canvas());

    // HomePage recreates LiveMap when crossing the 750px breakpoint.
    // Refitting must work in both directions, unlike a same-layout resize.
    Object.assign(box,{width:440,height:330});
    browserPage.setViewport({width:440,height:454});
    await frames();
    assert.equal(canvas().width,440);
    await compare(raw,canvas(),{scale:5,x:-30,y:-35});
    Object.assign(box,{width:880,height:660});
    browserPage.setViewport({width:1320,height:724});
    await frames();
    await compare(raw,canvas());

    // Inspect the obstacle before routing a tap to a room.
    mouse("mousedown",590,100);mouse("mouseup",590,100);
    assert.ok(find("#modal").open);
    assert.equal(find("#modal h2").textContent,"Obstacle Information");
    assert.ok(find("#modal section").textContent.includes("cable <b>"));
    assert.equal(find("#modal b"),null);
    assert.equal(find("#obstacle-photo").getAttribute("src"),"./api/v2/robot/capabilities/ObstacleImagesCapability/img/a%2Fb");
    find("#obstacle-photo").dispatchEvent(new window.Event("error"));
    assert.match(find("#obstacle-photo").getAttribute("src"),/^data:image\/svg\+xml,/);
    await click("[data-action=cancel]");
    mouse("mousedown",75,65,2);mouse("mouseup",75,65,2);
    await frames();
    assert.deepEqual(pixel(830,590),floor);
    mouse("mousedown",75,65);mouse("mousemove",78,69);mouse("mouseup",78,69);
    await waitFor(()=>pixel(830,590)[2]===153);
    await compare(raw,canvas(),{selected:["1"]});
    await click('[data-action="start"]');
    assert.ok(find("#modal").open);
    assert.match(find("#modal h2").textContent,/full cleanup/);
    await click('[data-action="cancel"]');
    assert.deepEqual(commands,[]);
    await click('[data-action="start"]');
    await click('[data-action="full-cleanup"]');
    await waitFor(()=>commands.length===1);
    assert.deepEqual(commands,[{action:"start"}]);
    assert.equal(find("#modal").open,false);
    // Selection order survives successive repaints.
    const background=pixel(350,65);
    mouse("mousedown",350,65);mouse("mouseup",350,65);
    await waitFor(()=>pixel(350,65)[1]>background[1]);
    await compare(raw,canvas(),{selected:["1","2"]});
    mouse("mousedown",350,65);mouse("mouseup",350,65);
    await waitFor(()=>pixel(350,65)[1]===background[1]);
    await compare(raw,canvas(),{selected:["1"]});
    const moved=replacement("two",69);
    publish(moved);
    await waitFor(()=>pixel(630,530)[0]>150);
    await compare(moved,canvas(),{selected:["1"]});
    touch("touchstart",[7,75,65]);touch("touchend",[7,75,65]);
    await waitFor(()=>pixel(830,590)[2]===255);
    await compare(moved,canvas());
    // Keep the viewport responsive while holding only the most recent SSE.
    mouse("mousedown",100,100);mouse("mousemove",106,100);
    publish(replacement("three",63));
    const latest=replacement("four",60);
    publish(latest);
    mouse("mousemove",120,110);
    await sleep(80);
    await compare(moved,canvas(),{x:-40,y:-60});
    mouse("mouseup",120,110);
    await waitFor(()=>pixel(560,540)[0]>150);
    await compare(latest,canvas(),{x:-40,y:-60});
    // Same nonce is ignored. Wheel zoom stays anchored and debounces for 250ms.
    publish(replacement("four",76));
    await sleep(50);
    await compare(latest,canvas(),{x:-40,y:-60});
    wheel(560,540,-200);
    publish(moved);
    await sleep(65);
    await compare(latest,canvas(),{scale:20,x:-640,y:-660});
    await waitFor(()=>pixel(740,540)[0]>150);
    await compare(moved,canvas(),{scale:20,x:-640,y:-660});
    wheel(560,540,200);
    await sleep(300);
    await compare(moved,canvas(),{x:-40,y:-60});
    touch("touchstart",[3,450,400]);
    touch("touchstart",[4,550,400]);
    touch("touchmove",[4,650,400]);
    await frames();
    await compare(moved,canvas(),{scale:20,x:-530,y:-520});
    touch("touchend",[4,650,400]);
    touch("touchmove",[3,460,410]);
    touch("touchend",[3,460,410]);
    await frames();
    await compare(moved,canvas(),{scale:20,x:-520,y:-510});
    box.width=940;
    window.dispatchEvent(new window.Event("resize"));
    await frames();
    assert.equal(canvas().width,940);
    await compare(moved,canvas(),{scale:20,x:-520,y:-510});
    box.width=0;
    window.dispatchEvent(new window.Event("resize"));
    assert.equal(canvas().width,940);
    box.width=940;
    Object.defineProperty(document,"hidden",{configurable:true,value:true});
    document.dispatchEvent(new window.Event("visibilitychange"));
    publish(raw);
    await sleep(80);
    await compare(moved,canvas(),{scale:20,x:-520,y:-510});
    Object.defineProperty(document,"hidden",{configurable:true,value:false});
    document.dispatchEvent(new window.Event("visibilitychange"));
    await waitFor(()=>pixel(860,555)[0]===0);
    await sleep(50);
    await compare(raw,canvas(),{scale:20,x:-520,y:-510});
    box.width=880;
    await navigateMap("robot_coverage");
    await waitFor(()=>pixel(680,530)[0]>150);
    await compare(raw,canvas(),{coverage:true});
    await click("[data-action=coverage-help]");
    assert.match(find("#modal section").textContent,/thicker stroke/);
    await click("[data-action=cancel]");
    function status(value){
        data[attrs]=[{__class:"StatusStateAttribute",value}];
        assert.ok(streams.get(attrs)?.write("event: StateAttributesUpdated\ndata: "+JSON.stringify(data[attrs])+"\n\n"));
    }
    await checkEdits({raw,canvas,frames,mouse,touch,navigateMap,publish,status,edits,response,pixel});
    await navigateMap("spectator");
    await waitFor(()=>find("#camera-viewer svg"));
    await waitFor(()=>pixel(680,530)[0]>150);
    await compare(raw,canvas());
    mouse("mousedown",75,65);mouse("mouseup",75,65);
    await frames();
    await compare(raw,canvas());
    wheel(400,300,-100);
    await frames();
    await compare(raw,canvas(),{scale:10/0.75,x:400-460/0.75,y:300-370/0.75});
    wheel(400,300,100);
    await frames();
    await compare(raw,canvas());
    wheel(590,100,-300);
    await frames();
    await compare(raw,canvas(),{scale:40,x:-2010,y:-580});
    wheel(590,100,300);
    await sleep(280);
    await compare(raw,canvas());
    await click("#dark");
    await waitFor(()=>pixel(830,590)[2]===204);
    await compare(raw,canvas(),{palette:"dark"});
    await click("#dark");
    await waitFor(()=>pixel(830,590)[2]===255);
    await navigateMap("segments");
    await waitFor(()=>pixel(780,530)[0]>0);
    await compare(raw,canvas(),{editor:"segments"});
    assert.deepEqual(pixel(680,530),floor);
    mouse("mousedown",75,65);mouse("mouseup",75,65);
    await waitFor(()=>pixel(830,590)[2]===153);
    await compare(raw,canvas(),{editor:"segments",selected:["1"]});
    await navigateMap("virtual_restrictions");
    await waitFor(()=>pixel(780,530)[0]>0);
    await compare(raw,canvas(),{editor:"restrictions"});
    assert.deepEqual(pixel(680,530),floor);
    assert.ok(pixel(740,80)[0]>0);
    assert.deepEqual(pixel(680,400),floor);
    // Ordinary updates refresh map data without replacing editor objects.
    const noRestrictions=replacement("external",70);
    noRestrictions.entities=noRestrictions.entities.filter(e=>!["virtual_wall","no_go_area","no_mop_area"].includes(e.type));
    publish(noRestrictions);
    await waitFor(()=>pixel(645,465)[0]===51);
    assert.ok(pixel(740,80)[0]>0);
    publish(raw);
    await waitFor(()=>pixel(95,500)[0]===51);
    await navigateMap("annotations");
    await waitFor(()=>pixel(780,530)[0]>0);
    await compare(raw,canvas(),{editor:"annotations"});
    assert.deepEqual(pixel(740,80),floor);
    assert.notDeepEqual(pixel(680,400),floor);
    publish({...raw,metaData:{version:2,nonce:"bad"},pixelSize:0});
    await waitFor(()=>find("#map-error").textContent.includes("invalid map"));
    publish({...raw,metaData:{version:2,nonce:"empty"},layers:[],entities:[]});
    await waitFor(()=>find("#map-error").textContent==="No map data");
    await frames();
    assert.deepEqual(pixel(830,590),blank);
    data[mapPath]=raw;
    await click("#map-retry");
    await waitFor(()=>pixel(830,590)[2]===255);
    box.dpr=2;
    await navigateMap("spectator");
    await waitFor(()=>find("#camera-viewer svg"));
    await waitFor(()=>pixel(1360,1060)[0]>150);
    assert.equal(canvas().width,1760);
    await compare(raw,canvas(),{scale:20,x:-120,y:-140});
    mouse("mousedown",250,200);mouse("mousemove",260,205);mouse("mousemove",270,215);mouse("mouseleave",270,215);
    await frames();
    await compare(raw,canvas(),{scale:20,x:-80,y:-110});
    // Round fractional contact positions only after multiplying by DPR.
    touch("touchstart",[3,105.125,110.375]);
    touch("touchmove",[3,119.25,111]);
    touch("touchmove",[3,120.5,123.125]);
    touch("touchcancel",[3,120.5,123.125]);
    await frames();
    await compare(raw,canvas(),{scale:20,x:-49,y:-85});
    // Unscaled Apple canvas policy and a fresh, non-integral fit.
    Object.defineProperty(window.navigator,"vendor",{value:"Apple Computer, Inc."});
    box.width=833;box.height=505;
    await navigateMap("robot_coverage");
    assert.equal(canvas().width,833);
    assert.equal(canvas().height,505);
    await waitFor(()=>pixel(600,405)[3]>0);
    await route("/options/connectivity");
    await waitFor(()=>!streams.has(mapPath));
}
try{
    if(useWorker)await workerTest();
    await run();
    assert.deepEqual(unknown,[]);
    console.log(useWorker?"Worker":"Local","Wasm map passed,",matches,"exact frame comparisons");
}catch(e){
    console.error(e,unknown,find("#map-error")?.textContent);
    process.exitCode=1;
}finally{
    server.close();server.closeAllConnections();process.exit(process.exitCode??0);
}
