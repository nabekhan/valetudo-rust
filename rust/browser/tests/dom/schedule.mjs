// Release Wasm, real fetch and DOM events. The TypeScript client, converters
// and React components are loaded only by this differential test.
import assert from "node:assert/strict";
import {createServer} from "node:http";
import {once} from "node:events";
import {readFileSync,writeFileSync} from "node:fs";
import {setTimeout as sleep} from "node:timers/promises";
import {mount,find,waitFor,click,fill,route} from "./environment.mjs";
import {scheduleReference} from "./controls-reference.mjs";

const scenario=process.argv[2]??"editor";
const all=selector=>[...document.querySelectorAll(selector)];
const act=name=>click('[data-action="'+name+'"]');
const segmentPath="/robot/capabilities/MapSegmentationCapability";
const presets=[
    ["fan_speed_control","FanSpeedControlCapability",["turbo","high","custom","off","min","max","low","medium"]],
    ["water_usage_control","WaterUsageControlCapability",["high","off","custom","medium"]],
    ["operation_mode_control","OperationModeControlCapability",["mop","vacuum_and_mop","vacuum_then_mop","vacuum","custom"]]
];
const pathFor=cap=>"/robot/capabilities/"+cap+"/presets";
const types=presets.map(p=>p[0]);
const props={supportedActions:["segment_cleanup","full_cleanup"],supportedPreActions:types};
const template={enabled:true,id:"",hour:6,minute:0,dow:[1,2,3,4,5],action:{type:"full_cleanup",params:{}}};
const timers={
    zzz:{...template,id:"zzz",hour:0,minute:1,label:'<Kitchen> & "Desk"',dow:[0,5],__class:"ValetudoTimer",metaData:{test:true},
        action:{type:"segment_cleanup",params:{segment_ids:["missing","b"],custom_order:true,iterations:3}},
        pre_actions:[{type:"fan_speed_control",params:{value:"max"}}]},
    aaa:{...template,id:"aaa",enabled:false,hour:23,minute:55,dow:[6]},
    legacy:{...template,id:"legacy",action:{type:"unavailable",params:{}}}
};
const now=Date.now();
const events=[
    {__class:"ErrorStateValetudoEvent",message:"",timestamp:now-90000},
    {__class:"PendingMapChangeValetudoEvent",timestamp:new Date(now-4500000).toISOString()},
    {__class:"DustBinFullValetudoEvent",timestamp:now+86400000},
    {__class:"MopAttachmentReminderValetudoEvent",timestamp:now-86400001},
    {__class:"MissingResourceValetudoEvent",message:"<b>Missing file</b>"},
    {__class:"ConsumableDepletedValetudoEvent",type:"brush",subType:"side_right"},
    {__class:"ValetudoUpdatedValetudoEvent",newVersion:"2026.10"},
    {__class:"ValetudoRuntimeErrorValetudoEvent",reason:"out of memory",description:""},
    {__class:"ValetudoRuntimeErrorValetudoEvent",reason:"unused",description:"Restarted",processed:true},
    {__class:"ConsumableDepletedValetudoEvent",type:"sensor"},
    {__class:"<unknown>"}
].map((e,i)=>({id:"event-"+i,processed:false,timestamp:now,...e}));
const data={
    "/valetudo":{welcomeDialogDismissed:true,embedded:false},
    "/robot/capabilities":["BasicControlCapability","MapSegmentationCapability",...presets.map(p=>p[1])],
    "/events":events,
    "/timers":timers,
    "/timers/properties":props,
    [segmentPath]:[{id:"a",name:"<A>"},{id:"b",name:"Shower"},{id:"c"}],
    [segmentPath+"/properties"]:{iterationCount:{min:1,max:3},customOrderSupport:true}
};
for(const [,cap,values] of presets)data[pathFor(cap)]=values;
const reads=[],writes=[],unknown=[];
let status=200;
let delay=0;
let browserPage;
const failures=new Set();
if(["limited","mobile"].includes(scenario)){
    props.supportedPreActions=[];
    props.supportedActions=["full_cleanup"];
    data["/timers"]={};
}
if(scenario==="failure"){
    failures.add("/timers/properties");
    failures.add("/events");
}
const labels=["Cafe\u0301 🧹 夜", "a".repeat(22)+"🧹!", "<b>洗浄</b>"];
const original=scenario==="interactive"
    ?await (await import("./timer-dialog-reference.mjs")).originalDialog(data,template,labels):null;
const reference=original?.oracle??scheduleReference(data);
const server=createServer(async(req,res)=>{
    if(req.url==="/test/"){
        res.setHeader("Content-Type","text/html");
        return res.end(readFileSync("target/assets/index.html"));
    }
    if(!req.url.startsWith("/test/api/v2/")){res.writeHead(404);return res.end()}
    const path=req.url.slice("/test/api/v2".length);
    if(req.method==="GET"){
        reads.push(path);
        if(!(path in data)){unknown.push(path);res.writeHead(404);return res.end()}
        if(failures.has(path)){res.writeHead(503);return res.end()}
        const snapshot=JSON.stringify(data[path]);
        if(delay)await sleep(delay);
        res.setHeader("Content-Type","application/json");
        return res.end(snapshot);
    }
    let raw="";
    for await(const chunk of req)raw+=chunk;
    if(raw)assert.match(req.headers["content-type"],/^application\/json/);
    const body=raw?JSON.parse(raw):undefined;
    writes.push([req.method,path,body]);
    if(status===200||req.method==="DELETE"&&status===204){
        const id=path.split("/")[2];
        if(path.startsWith("/events/"))events.find(e=>e.id===id).processed=true;
        else if(req.method==="POST")data["/timers"].created={...body,id:"created"};
        else if(req.method==="DELETE")delete data["/timers"][id];
        else if(!path.endsWith("/action"))data["/timers"][id]=body;
    }
    res.writeHead(status);res.end();
});
server.listen(0,"127.0.0.1");
await once(server,"listening");
const normalize=el=>el.textContent.replace(/\s+/g,"");
const count=path=>reads.filter(key=>key===path).length;
const change=(selector,value)=>{
    const field=find(selector);
    assert.ok(field,selector);
    field.value=value;
    assert.equal(field.value,value);
    field.dispatchEvent(new window.Event("change",{bubbles:true}));
};
let comparisons=0;
async function compare(method,...args){
    const original=await reference.request(method,...args);
    assert.deepEqual(writes[comparisons],original,method);
    comparisons++;
}
function checkCards(){
    const actual=all(".timer-card");
    assert.deepEqual(actual.map(card=>card.dataset.timer),Object.keys(data["/timers"]));
    for(const card of actual){
        const timer=data["/timers"][card.dataset.timer];
        const rendered=reference.card(timer);
        assert.equal(normalize(card),normalize(rendered));
        assert.equal(card.querySelector("input").checked,timer.enabled);
        assert.equal(card.querySelector("input").disabled,true);
        const local=reference.convertTimer(timer,-new Date().getTimezoneOffset());
        assert.deepEqual([...card.querySelectorAll("[data-selected=true]")].map(n=>n.title),
            reference.weekdays.filter(d=>local.dow.includes(d.dow)).map(d=>d.label));
    }
}
async function editor(){
    checkCards();
    await act("timer-help");
    assert.match(find("#modal").textContent,/DST rules/);
    await act("cancel");
    await act("timer-add");
    assert.equal(find("#timer-title").textContent,"Add timer");
    assert.equal(find("#timer-time").value,"06:00");
    assert.equal(find("#timer-action").value,"full_cleanup");
    assert.ok(find("#timer-editor").textContent.includes(Intl.DateTimeFormat().resolvedOptions().timeZone));
    assert.deepEqual(all("#timer-action option").map(o=>o.textContent),props.supportedActions.map(v=>reference.actionLabels[v]));
    assert.deepEqual(all("[data-day]").filter(el=>el.checked).map(el=>+el.dataset.day),template.dow);
    assert.equal(find("#timer-enabled").checked,true);
    await waitFor(()=>all(".timer-preset select").length===3);
    for(const [kind,,values] of presets){
        assert.equal(find("#preset-"+kind).value,"");
        assert.deepEqual(all("#preset-"+kind+" option").filter(o=>o.value).map(o=>[o.value,o.textContent]),reference.presets(values));
    }
    await act("timer-cancel");
    assert.equal(writes.length,0);
    await act("timer-add");
    fill("timer-time","23:59");
    const time=new Date();
    time.setHours(23,59,0,0);
    assert.equal(find("#timer-utc").textContent,"UTC: "+time.toISOString().slice(11,16));
    fill("timer-label","abcdefghijklmnopqrstuvwxyz");
    assert.equal(find("#timer-label").value,"abcdefghijklmnopqrstuvwx");
    await click("#timer-enabled");
    await click("#timer-day-6");
    await click("#timer-day-2");
    await click("#enable-fan_speed_control");
    change("#preset-fan_speed_control","high");
    change("#preset-operation_mode_control","vacuum_then_mop");
    await click("#enable-operation_mode_control");
    await click("#enable-water_usage_control");
    await click("#enable-fan_speed_control");
    await click("#enable-fan_speed_control");
    change("#timer-action","segment_cleanup");
    await waitFor(()=>find("#timer-available"));
    assert.equal(find("#timer-save").disabled,true);
    assert.deepEqual(all("#timer-iterations option").map(o=>o.textContent),["1 Iteration","2 Iterations","3 Iterations"]);
    await click('#timer-available [data-segment="b"]');
    await click('#timer-available [data-segment="a"]');
    await click('#timer-selected [data-segment="b"]');
    await click('#timer-available [data-segment="b"]');
    await click("#timer-order");
    change("#timer-iterations","3");
    const expected={...template,enabled:false,dow:[1,3,4,5,6],hour:23,minute:59,label:"abcdefghijklmnopqrstuvwx",
        pre_actions:[{type:"operation_mode_control",params:{value:"vacuum_then_mop"}},{type:"fan_speed_control",params:{value:"high"}}],
        action:{type:"segment_cleanup",params:{segment_ids:["a","b"],iterations:3,custom_order:true}}};
    assert.equal(!find("#timer-save").disabled,reference.validate(expected.action));
    const segmentUI=reference.segments(expected.action.params);
    assert.deepEqual(all("#timer-lists li").map(normalize),[...segmentUI.querySelectorAll("li")].map(normalize));
    await act("timer-save");
    await waitFor(()=>find("[data-timer=created]"));
    await compare("sendTimerCreation",reference.convertTimer(expected,new Date().getTimezoneOffset()));
    checkCards();
    await click("[data-timer=zzz] [data-action=timer-edit]");
    await waitFor(()=>find("#timer-selected"));
    assert.equal(find("#timer-label").value,timers.zzz.label);
    assert.equal(find("#preset-fan_speed_control").value,"max");
    assert.deepEqual(all("#timer-selected li").map(n=>n.textContent),["Unnamed segment: missing","Shower"]);
    const saved=structuredClone(timers.zzz);
    await click('#timer-selected [data-segment="missing"]');
    await click('#timer-selected [data-segment="b"]');
    assert.ok(find("#timer-save").disabled);
    change("#timer-action","full_cleanup");
    fill("timer-label","");
    await click("#enable-fan_speed_control");
    const edited={...saved,action:template.action,pre_actions:[]};
    delete edited.label;
    await act("timer-save");
    await waitFor(()=>!find("[data-timer=zzz]").textContent.includes("Kitchen"));
    await compare("sendTimerUpdate",edited);
    await click("[data-timer=legacy] [data-action=timer-edit]");
    assert.ok(find("#timer-save").disabled);
    assert.match(find("#timer-params").textContent,/does not exist/);
    change("#timer-action","full_cleanup");
    assert.ok(!find("#timer-save").disabled);
    await act("timer-cancel");
    for(const cmd of ["execute","delete"]){
        await click("[data-timer=created] [data-action=timer-"+cmd+"]");
        assert.ok(find("#modal").textContent.includes('"'+expected.label+'"'));
        assert.equal(find("#modal [autofocus]").textContent,"Yes");
        await act("cancel");
        assert.equal(writes.length,comparisons);
        const old=find("[data-timer=created]");
        await click("[data-timer=created] [data-action=timer-"+cmd+"]");
        if(cmd==="delete")status=204;
        await act("timer-"+cmd+"-confirm");
        await waitFor(()=>!old.isConnected);
        if(cmd==="execute")await compare("sendTimerAction","created","execute_now");
        else await compare("deleteTimer","created");
    }
    assert.equal(count("/timers"),5);
    assert.equal(count("/timers/properties"),1);
    assert.equal(find("#snacks").textContent,"");
}
async function interactive(){
    await act("timer-add");
    await waitFor(()=>all(".timer-preset select").length===3);
    await click("#timer-enabled");
    const observed=labels.map(label=>{
        fill("timer-label",label);
        return find("#timer-label").value;
    });
    assert.deepEqual(observed,[labels[0],labels[1].slice(0,24),labels[2]]);
    assert.deepEqual(observed,original.observed);
    // A half surrogate is not a valid Rust scalar. Keep only the intact prefix.
    fill("timer-label","a".repeat(23)+"🧹");
    assert.equal(find("#timer-label").value,"a".repeat(23));
    writeFileSync("target/labels.json",JSON.stringify({original:original.observed,rust:observed}));
    fill("timer-label","Early <kitchen> & dining room");
    await click("#timer-day-0");
    fill("timer-time","00:01");
    await click("#enable-fan_speed_control");
    change("#preset-fan_speed_control","high");
    change("#preset-water_usage_control","medium");
    await click("#enable-water_usage_control");
    await click("#enable-operation_mode_control");
    change("#preset-operation_mode_control","vacuum_then_mop");
    await click("#enable-fan_speed_control");
    await click("#enable-fan_speed_control");
    change("#timer-action","segment_cleanup");
    await waitFor(()=>find("#timer-iterations"));
    assert.ok(find("#timer-save").disabled);
    change("#timer-iterations","2");
    await click("#timer-order");
    await click("#timer-available [data-segment=b]");
    assert.ok(!find("#timer-save").disabled);
    await click("#timer-available [data-segment=a]");
    await click("#timer-selected [data-segment=b]");
    await click("#timer-available [data-segment=b]");
    await act("timer-save");
    await waitFor(()=>find("[data-timer=created]"));
    await compare("sendTimerCreation",original.expected);
    const steps=[];
    for(const [action,choice,expected] of original.card){
        const before=writes.length;
        const old=find("[data-timer=aaa]");
        await click("[data-timer=aaa] [data-action=timer-"+action+"]");
        const dialog=find(action==="edit"?"#timer-editor":"#modal");
        assert.ok(dialog.open);
        if(choice==="Escape"){
            // happy-dom lacks requestClose. Supply the native cancel default
            // only if no handler prevented dismissal.
            if(dialog.dispatchEvent(new window.Event("cancel",{cancelable:true})))dialog.close();
        }else if(action==="edit"){
            await act(choice==="Save"?"timer-save":"timer-cancel");
        }else{
            await act(choice==="Yes"?"timer-"+action+"-confirm":"cancel");
        }
        await waitFor(()=>!dialog.open);
        if(expected.length)await waitFor(()=>!old.isConnected);
        const actual=writes.slice(before);
        assert.deepEqual(actual,expected,action+" "+choice);
        steps.push([action,choice,actual]);
        comparisons+=actual.length;
    }
    writeFileSync("target/timer-card.json",JSON.stringify({original:original.card,rust:steps}));
}
async function notifications(){
    await waitFor(()=>find("#badge").textContent==="10");
    await act("events");
    const rows=all("#event-rows>div");
    assert.equal(rows.length,events.length);
    for(const [i,event] of events.entries()){
        const original=reference.event(event);
        assert.equal(normalize(rows[i]),normalize(original),event.__class);
        assert.deepEqual([...rows[i].querySelectorAll("button")].map(b=>[b.textContent,b.disabled]),
            [...original.querySelectorAll("button")].map(b=>[b.textContent,b.disabled]));
        assert.equal(rows[i].querySelector("small")?.title,original.querySelector("[title]")?.title);
    }
    assert.equal(find("#events b"),null);
    assert.equal(find("#events .processed").textContent.includes("Restarted"),true);
    for(const index of [0,1,2,3,4,5,6,7]){
        const id="event-"+index;
        const interaction=index===1?"yes":index===5?"reset":"ok";
        const selector='[data-id="'+id+'"][data-response="'+interaction+'"]';
        const before=find(selector);
        await click(selector);
        await waitFor(()=>!before.isConnected&&find(selector).disabled);
        await compare("sendValetudoEventInteraction",{id,interaction:{interaction}});
        assert.equal(find("#badge").textContent,String(9-index));
    }
    data["/events"]=[];
    delay=180;
    await act("events-refresh");
    assert.ok(find("#events-refresh [role=progressbar]"));
    await waitFor(()=>find("#event-rows").textContent==="No events");
    assert.equal(find("#badge").textContent,"");
    delay=0;
    data["/events"]=Array.from({length:101},(_,i)=>({...events[2],id:"many"+i,processed:false}));
    await act("events-refresh");
    await waitFor(()=>find("#badge").textContent==="99+");
    await act("events-close");
    assert.equal(find("#events").open,false);
}
async function limited(){
    assert.match(find("#timer-cards").textContent,/don't have any timers/);
    await act("timer-add");
    assert.equal(find(".timer-preset"),null);
    assert.equal(all("#timer-action option").length,1);
    for(const day of template.dow)await click("#timer-day-"+day);
    const narrow=window.matchMedia("(max-width: 899.95px)").matches;
    assert.equal(narrow,scenario==="mobile");
    assert.equal(all("[data-day]").filter(c=>c.checked).length,narrow?0:1);
    await act("timer-save");
    await waitFor(()=>find(".timer-card"));
    await compare("sendTimerCreation",reference.convertTimer({...template,dow:narrow?[]:[5]},new Date().getTimezoneOffset()));
    assert.equal(reads.some(p=>p.endsWith("/presets")),false);
}
async function failure(){
    await waitFor(()=>find("#page .error")&&find("#badge").textContent==="!",11000);
    assert.equal(find("#page .error").textContent,"Error loading timers");
    failures.clear();
    await act("events");
    await act("events-refresh");
    await waitFor(()=>find("#badge").textContent==="10");
    status=500;
    await click("[data-id=event-0]");
    await waitFor(()=>find("#events .alerts").textContent.includes("Valetudo Events settings"));
    assert.equal(find("[data-id=event-0]").disabled,false);
    await compare("sendValetudoEventInteraction",{id:"event-0",interaction:{interaction:"ok"}});
    await act("events-close");
    await act("retry");
    await waitFor(()=>find("#timer-cards"));
    failures.add(pathFor(presets[0][1]));
    failures.add(segmentPath);
    await act("timer-add");
    change("#timer-action","segment_cleanup");
    await waitFor(()=>all("#timer-editor .error").length===2,11000);
    assert.match(find("#timer-editor").textContent,/Error loading FanSpeedControlCapability/);
    assert.match(find("#timer-editor").textContent,/Error loading MapSegmentationCapability/);
    change("#timer-action","full_cleanup");
    status=201;
    await act("timer-save");
    await waitFor(()=>find("#snacks").textContent.includes("Could not create timer"));
    await compare("sendTimerCreation",reference.convertTimer(template,new Date().getTimezoneOffset()));
    assert.equal(find("[data-timer=created]"),null);
    assert.equal(count("/timers"),2);
}
async function transactions(){
    // A successful write followed by a failed one-shot read must not invent
    // a new snapshot. The next mounted query can recover it.
    failures.add("/timers");
    await act("timer-add");
    await act("timer-save");
    await waitFor(()=>find("#snacks").textContent.includes("HTTP 503 requesting /timers"));
    await compare("sendTimerCreation",reference.convertTimer(template,new Date().getTimezoneOffset()));
    assert.equal(count("/timers"),2);
    assert.equal(find(".timer-card[data-timer=created]"),null);
    failures.clear();
    document.dispatchEvent(new window.Event("visibilitychange"));
    await waitFor(()=>find(".timer-card[data-timer=created]"));
    status=204;
    await click("[data-timer=aaa] [data-action=timer-edit]");
    await act("timer-save");
    await waitFor(()=>find("#snacks").textContent.includes("Could not update timer"));
    await compare("sendTimerUpdate",timers.aaa);
    await click("[data-timer=aaa] [data-action=timer-execute]");
    assert.equal(find("#modal section").textContent,"Do you really want to execute this timer right now?");
    await act("timer-execute-confirm");
    await waitFor(()=>find("#snacks").textContent.includes("Could not send timer action"));
    await compare("sendTimerAction","aaa","execute_now");
    status=404;
    await click("[data-timer=aaa] [data-action=timer-delete]");
    await act("timer-delete-confirm");
    await waitFor(()=>find("#snacks").textContent.includes("HTTP 404 requesting /timers/aaa"));
    await compare("deleteTimer","aaa");
    assert.equal(count("/timers"),3);
    assert.ok(find(".timer-card[data-timer=aaa]"));
    await act("events");
    status=204;
    await click("[data-id=event-1][data-response=no]");
    await waitFor(()=>find("#events .alerts").textContent.includes("Could not interact with event"));
    assert.equal(find("#badge").textContent,"10");
    await compare("sendValetudoEventInteraction",{id:"event-1",interaction:{interaction:"no"}});
    status=200;
    failures.add("/events");
    await click("[data-id=event-1][data-response=no]");
    await waitFor(()=>find("#events .alerts").textContent.includes("HTTP 503 requesting /events"));
    await compare("sendValetudoEventInteraction",{id:"event-1",interaction:{interaction:"no"}});
    assert.equal(count("/events"),2);
    assert.equal(find("#badge").textContent,"10");
    failures.clear();
    await act("events-refresh");
    await waitFor(()=>find("#badge").textContent==="9");
}
async function queries(){
    await act("timer-add");
    await waitFor(()=>all(".timer-preset select").length===3);
    change("#timer-action","segment_cleanup");
    await waitFor(()=>find("#timer-iterations"));
    const expected=await Promise.all([
        ["fetchValetudoEvents"],["fetchTimerInformation"],["fetchTimerProperties"],
        ["fetchSegments"],["fetchMapSegmentationProperties"],
        ...presets.map(([,cap])=>["fetchPresetSelections",cap])
    ].map(args=>reference.request(...args)));
    const requested=reads.filter(p=>p!=="/valetudo"&&p!=="/robot/capabilities").map(path=>["GET",path,undefined]);
    const byPath=(a,b)=>a[1].localeCompare(b[1]);
    assert.deepEqual(requested.sort(byPath),expected.sort(byPath));
    change("#timer-action","full_cleanup");
    change("#timer-action","segment_cleanup");
    await waitFor(()=>find("#timer-iterations"));
    assert.equal(count(segmentPath),2);
    assert.equal(count(segmentPath+"/properties"),1);
    await act("timer-cancel");

    // Delay an older inbox snapshot until after a response is committed.
    // Its arrival must not re-enable the acknowledged event.
    await act("events");
    delay=450;
    await act("events-refresh");
    await waitFor(()=>count("/events")===2);
    delay=0;
    await click("[data-id=event-0]");
    await waitFor(()=>find("#badge").textContent==="9");
    await compare("sendValetudoEventInteraction",{id:"event-0",interaction:{interaction:"ok"}});
    await waitFor(()=>!find("#events-refresh").disabled);
    assert.ok(find("[data-id=event-0]").disabled);
    assert.equal(find("#badge").textContent,"9");
    assert.equal(count("/events"),3);
    console.log("Matched",expected.length,"original GET requests and retained the newer inbox snapshot");
}
async function layout(){
    const sheet=document.createElement("style");
    sheet.textContent=readFileSync("target/assets/shell.css","utf8");
    document.head.appendChild(sheet);
    const style=selector=>window.getComputedStyle(find(selector));
    browserPage.setViewport({width:1200,height:800});
    await act("timer-add");
    await waitFor(()=>find("#preset-fan_speed_control"));
    assert.equal(style("#timer-editor").display,"flex");
    assert.equal(style("#timer-day-0").opacity,"0");
    assert.equal(style(".timer-days").display,"flex");
    fill("timer-label","Keep on resize");
    browserPage.setViewport({width:360,height:650});
    await sleep(25);
    // Happy DOM keeps previously computed styles through resize. Reattach
    // the same release stylesheet to force a fresh media query evaluation.
    sheet.remove();
    document.head.appendChild(sheet);
    assert.notEqual(style("#timer-day-0").opacity,"0");
    assert.equal(style(".timer-days").flexWrap,"wrap");
    assert.equal(style(".timer-preset").flexWrap,"wrap");
    const cancel=new window.Event("cancel",{bubbles:false,cancelable:true});
    find("#timer-editor").dispatchEvent(cancel);
    assert.ok(cancel.defaultPrevented);
    assert.equal(find("#timer-label").value,"Keep on resize");
    await act("timer-cancel");
    await act("events");
    assert.equal(style("#event-rows").overflowY,"auto");
    await act("events-close");
    assert.equal(writes.length,0);
}
async function races(){
    data[segmentPath+"/properties"].customOrderSupport=false;
    delay=250;
    await act("timer-add");
    change("#timer-action","segment_cleanup");
    await act("timer-cancel");
    await act("timer-add");
    fill("timer-label","New draft");
    await sleep(350);
    assert.equal(find("#timer-label").value,"New draft");
    assert.equal(find("#timer-segments"),null);
    assert.equal(find("#timer-action").value,"full_cleanup");
    change("#timer-action","segment_cleanup");
    await waitFor(()=>find("#timer-available"));
    assert.equal(find("#timer-order"),null);
    await click("[data-segment=a]");
    data[segmentPath]=[{id:"d",name:"New segment"}];
    data["/timers"].aaa.label="Changed remotely";
    document.dispatchEvent(new window.Event("visibilitychange"));
    await waitFor(()=>find("[data-segment=d]"));
    assert.match(find("#timer-cards").textContent,/Changed remotely/);
    assert.equal(find("#timer-label").value,"New draft");
    assert.equal(find("#timer-selected li").textContent,"Unnamed segment: a");
    await act("timer-save");
    await route("/valetudo/about");
    await sleep(400);
    assert.equal(find("#timer-cards"),null);
    assert.ok(find("#page img.brand"));
    const expected={...template,label:"New draft",action:{type:"segment_cleanup",params:{segment_ids:["a"]}}};
    await compare("sendTimerCreation",reference.convertTimer(expected,new Date().getTimezoneOffset()));
    await route("/valetudo/timers");
    await waitFor(()=>find("[data-timer=created]"));
    assert.equal(count("/timers/properties"),1);
}
try{
    await mount("http://127.0.0.1:"+server.address().port+"/test/#/valetudo/timers",undefined,(_,page)=>{
        browserPage=page;
        if(scenario==="mobile")page.setViewport({width:370,height:710});
    });
    if(scenario!=="failure")await waitFor(()=>find("#timer-cards"));
    await ({editor,interactive,notifications,limited,mobile:limited,failure,races,transactions,layout,queries})[scenario]();
    assert.deepEqual(unknown,[]);
    assert.equal(comparisons,writes.length);
    console.log("Schedule",scenario,"passed",reads.length,"reads and",comparisons,"original request comparisons",Intl.DateTimeFormat().resolvedOptions().timeZone);
}catch(e){
    console.error(e,globalThis.document&&find("#snacks")?.textContent);
    process.exitCode=1;
}finally{
    server.close();
    process.exit(process.exitCode??0);
}
