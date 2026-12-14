// Only the loopback fixture receives HTTP requests. No updater implementation,
// robot, system clock or host environment is involved in these scenarios.
import assert from "node:assert/strict";
import {createServer} from "node:http";
import {readFileSync,writeFileSync} from "node:fs";
import {once} from "node:events";
import {setTimeout as sleep} from "node:timers/promises";
import {mount,find,waitFor,click,fill,route} from "./environment.mjs";
import {adminReference,request} from "./controls-reference.mjs";

const scenario=process.argv[2]??"diagnostics";
const log="/valetudo/log/content",level="/valetudo/log/level",state="/updater/state";
const runtime="/system/runtime/info",host="/system/host/info";
const status=(name,extra={})=>({__class:"ValetudoUpdater"+name+"State",busy:false,...extra});
const approval=status("ApprovalPending",{version:"2.0",changelog:"## News\n\n**Read me** before updating.\n\n- First\n- Second\n\n(https://example.org/a(b)), www.example.org. news@example.org\n\n`https://example.org/code` [www.example.org](https://example.org)\n\n<details><summary>More</summary><kbd>Enter</kbd></details>"});
const downloaded=status("ApplyPending",{version:"2.0"});
const line=(n,type,text)=>"[2026-12-12T10:11:0"+n+".123Z] ["+type+"] "+text;
const data={
    "/valetudo/config/customizations":{friendlyName:"Office",ignored:"extra"},
    "/updater/config":{updateProvider:"github"},
    "/ntpclient/config":{enabled:false,server:"time.invalid",port:123,interval:5400000,timeout:5000},
    "/networkadvertisement/config":{enabled:true,ignored:"extra"},
    "/networkadvertisement/properties":{zeroconfHostname:"unit.local"},
    "/ntpclient/status":{state:{__class:"ValetudoNTPClientDisabledState"},robotTime:"12:34"},
    "/robot/capabilities":[],"/events":[],
    "/valetudo":{embedded:true,welcomeDialogDismissed:true,systemId:"synthetic-42"},
    "/valetudo/version":{release:"1.0",commit:"abc123"},
    "/robot":{manufacturer:"Example",modelName:"Model <A>",implementation:"SyntheticRobot"},
    "/robot/properties":{firmwareVersion:"1.2.3"},
    [host]:{hostname:"sample.local",arch:"arm",uptime:196151,
        mem:{total:268435456,free:134217728,valetudo_current:10485760,valetudo_max:16777216},
        cpus:[{usage:{user:7,nice:2,sys:0.5,idle:89.5,irq:1}},{usage:{user:1,nice:0,sys:3,idle:96,irq:0}}]},
    [runtime]:{uptime:340,uid:11,gid:0,pid:987,argv:["start","--quiet"],execPath:"/synthetic/bin/node",
        execArgv:["--a","--b"],versions:{v8:"dev",node:"test"},env:{Z_SAMPLE:"<img>",A_SAMPLE:"one"},
        phoenix:{canReincarnate:true,generation:7}},
    [log]:[line(1,"DEBUG","connect"),line(2,"ERROR","<b>broken</b>"),"  trace details",line(3,"INFO","ready")].join("\n"),
    [level]:{current:"info",presets:["trace","debug","info","warn","error"]},
    [state]:status("Idle",{currentVersion:"1.0"})
};
let stream,fail="",slow="",next=approval,reference,reads=0,compared=0;
const calls=[],writes=[],unknown=[];
const count=path=>calls.filter(p=>p===path).length;
const server=createServer(async(req,res)=>{
    if(req.url==="/admin/"){
        res.setHeader("Content-Type","text/html");
        return res.end(readFileSync("target/assets/index.html"));
    }
    if(!req.url.startsWith("/admin/api/v2/")){res.writeHead(404);return res.end()}
    const path=req.url.slice("/admin/api/v2".length);
    if(req.method==="PUT"){
        let body="";
        for await(const chunk of req)body+=chunk;
        assert.match(req.headers["content-type"],/^application\/json/);
        const payload=JSON.parse(body);
        writes.push([path,payload]);
        if(slow===path)await sleep(260);
        if(fail===path){res.writeHead(400);return res.end(JSON.stringify("Fixture refused this action"))}
        if(path===level)data[level].current=payload.level;
        else if(path==="/updater")data[state]=next;
        else if(["/ntpclient/config","/networkadvertisement/config","/updater/config"].includes(path)){
            data[path]=payload;
            if(path==="/updater/config")data[state]=status("Idle",{currentVersion:"new channel"});
        }
        else unknown.push(path);
        return res.end("OK");
    }
    calls.push(path);
    if(path===log+"/sse"){
        res.setHeader("Content-Type","text/event-stream");
        res.write("retry: 100\n\n");
        stream=res;
        res.on("close",()=>{if(stream===res)stream=undefined});
        return;
    }
    if(!Object.hasOwn(data,path)){unknown.push(path);res.writeHead(404);return res.end()}
    if(path===fail){res.writeHead(503);return res.end()}
    const snapshot=path===log?data[path]:JSON.stringify(data[path]);
    if(path===slow)await sleep(350);
    res.setHeader("Content-Type",path===log?"text/plain":"application/json");
    res.end(snapshot);
});
server.listen(0,"127.0.0.1");
await once(server,"listening");
const act=name=>click('[data-action="'+name+'"]');
const all=(root,selector)=>[...root.querySelectorAll(selector)];
const normalize=root=>root.textContent.replace(/\s+/g,"");
async function checkReads(...methods){
    for(const method of methods){
        const path=await reference.query("fetch"+method);
        assert.ok(count(path)>0,path);
        reads++;
    }
}
async function checkWrite(method,...args){
    const expected=await request(method,...args);
    assert.deepEqual(writes[compared++],expected);
}
async function diagnostics(){
    await route("/valetudo/system_information");
    await waitFor(()=>document.querySelectorAll(".info-grid").length===4);
    await checkReads("RobotInformation","RobotProperties","ValetudoInformation","ValetudoVersionInformation","SystemHostInfo","SystemRuntimeInfo");
    const react=reference.render("SystemInformation");
    assert.equal(normalize(find(".diagnostics")),normalize(react));
    for(const title of ["118.00 MiB","128.00 MiB","16.00 MiB","10.00 MiB","0.5 %","7 %"]){
        for(const root of [react,find(".diagnostics")])assert.ok(root.querySelector('[title="'+title+'"]'),title);
    }
    assert.equal(document.querySelectorAll(".ratio").length,3);
    assert.equal(find("#info-runtime img"),null);
    assert.ok(!find("#info-runtime").textContent.includes("Z_SAMPLE"));
    await act("admin-node");
    assert.match(find("#modal").textContent,/Node information.*execPath.*synthetic.*--a --b.*DependencyVersion.*v8dev.*nodetest/s);
    await click("#modal footer button");
    await act("admin-env");
    assert.deepEqual(all(document,"#modal tbody tr").map(e=>e.textContent),["A_SAMPLEone","Z_SAMPLE<img>"]);
    assert.equal(find("#modal img"),null);
    await click("#modal footer button");
    const prior=count(host);
    data[runtime].pid=321;
    await click("#refresh-runtime");
    await waitFor(()=>find("#info-runtime").textContent.includes("321"));
    assert.equal(count(host),prior);
    assert.equal(count(runtime),2);
    data[host].hostname="updated.local";
    await click("#refresh-host");
    await waitFor(()=>find("#info-host").textContent.includes("updated.local"));
    slow=runtime;
    await click("#refresh-runtime");
    assert.ok(find("#refresh-runtime").disabled);
    await route("/valetudo/about");
    await sleep(410);
    assert.equal(find("#page h2").textContent,"About Valetudo");
    assert.equal(find(".brand").getAttribute("src"),"valetudo_logo_with_name.svg");
    assert.equal(document.querySelectorAll(".about-copy a[rel=noopener]").length,5);
    assert.equal(find("#info-runtime"),null);
}
function event(text,type="LogMessage"){
    stream.write("event: "+type+"\ndata: "+text+"\n\n");
}
async function logs(){
    await route("/valetudo/log");
    await waitFor(()=>stream && find("#log-level")?.value==="info" && find(".logline"));
    await checkReads("ValetudoLog","ValetudoLogLevel");
    const rows=root=>all(root,".logline").map(el=>[".timestamp",".loglevel",".content"].map(s=>el.querySelector(s).textContent));
    const expected=rows(reference.render("Log"));
    assert.equal(expected.length,3);
    assert.deepEqual(rows(find("#log")),expected);
    assert.equal(find("#log b"),null);
    fill("log-filter","TRACE d");
    assert.deepEqual(rows(find("#log")),[expected[1]]);
    fill("log-filter","2026");assert.equal(rows(find("#log")).length,0);
    fill("log-filter","WaRn");
    event(line(4,"WARN","ignored"),"Other");
    event(line(5,"WARN","warning"));
    event("<img src=x>");
    await waitFor(()=>find("#log").textContent.includes("img"));
    assert.equal(find("#log img"),null);
    assert.equal(rows(find("#log")).length,1);
    assert.equal(find("#log .content").textContent,"warning\n<img src=x>");
    fill("log-filter","");
    const viewer=find("#log");
    const firstRow=viewer.firstElementChild;
    Object.defineProperties(viewer,{clientHeight:{value:80},scrollHeight:{value:200}});
    viewer.scrollTop=20;
    event(line(6,"TRACE","tracing"));
    await waitFor(()=>viewer.textContent.includes("tracing"));
    assert.equal(viewer.scrollTop,20);
    viewer.scrollTop=120;
    event(line(7,"DEBUG","tail"));
    await waitFor(()=>viewer.textContent.endsWith("tail") && viewer.lastElementChild.querySelector(".content").textContent==="tail");
    assert.equal(viewer.scrollTop,200);
    assert.ok(firstRow===viewer.firstElementChild,"live appends must preserve earlier rows");
    event("  <script>continuation</script>");
    await waitFor(()=>viewer.lastElementChild.querySelector(".content").textContent==="tail\n  <script>continuation</script>");
    assert.equal(viewer.querySelector("script"),null);
    assert.ok(firstRow===viewer.firstElementChild);
    const change=value=>{
        const select=find("#log-level");
        select.value=value;
        select.dispatchEvent(new window.Event("change",{bubbles:true}));
    };
    change("debug");
    await waitFor(()=>count(level)===2&&!find("#log-level").disabled);
    await checkWrite("sendValetudoLogLevel",{level:"debug"});
    assert.equal(find("#log-level").value,"debug");
    fail=level;change("error");
    await waitFor(()=>find("#snacks").textContent.includes("Log level"));
    await checkWrite("sendValetudoLogLevel",{level:"error"});
    assert.equal(find("#log-level").value,"debug");
    fail="";
    data[log]=line(8,"INFO","replacement");
    data[level].current="warn";
    await act("refresh-log");
    await waitFor(()=>viewer.textContent.includes("replacement") && find("#log-level").value==="warn");
    assert.equal(rows(viewer).length,1);
    await route("/valetudo/about");
    await waitFor(()=>!stream);
}
async function updater(){
    await route("/valetudo/updater");
    await waitFor(()=>find("#update-command"));
    await checkReads("UpdaterState");
    const compare=()=>{
        const react=reference.render("Updater");
        assert.equal(normalize(find("#page")),normalize(react));
        const button=find("#update-command");
        if(button){
            const original=all(react,"button").find(el=>normalize(el)===normalize(button));
            assert.ok(original);
            assert.equal(button.disabled,original.disabled);
        }
    };
    const set=async value=>{
        data[state]=value;
        await click("#refresh-updater");
        await waitFor(()=>!find("#refresh-updater").disabled);
        compare();
    };
    compare();
    await act("updater-help");
    assert.match(find("#modal").textContent,/No daily update check/);
    await act("cancel");
    slow="/updater";
    await click("#update-command");
    assert.ok(find("#update-command").disabled);
    await waitFor(()=>find(".changelog"));
    await checkWrite("sendUpdaterCommand","check");
    slow="";
    compare();
    assert.ok(find(".changelog").hasAttribute("open"));
    assert.equal(find(".changelog strong").textContent,"Read me");
    const {originalMarkdown}=await import("./original-markdown.mjs");
    const original=document.createElement("div");
    original.innerHTML=originalMarkdown(approval.changelog);
    const semantics=root=>Array.from(root.querySelectorAll("a,code,details summary,kbd,strong"),e=>[e.localName,e.textContent,e.getAttribute("href")]);
    assert.deepEqual(semantics(find(".changelog div")),semantics(original));
    writeFileSync("target/markdown.json",JSON.stringify({
        original:semantics(original),rust:semantics(find(".changelog div"))
    }));
    find(".changelog").removeAttribute("open");
    await click("#refresh-updater");
    assert.ok(!find(".changelog").hasAttribute("open"));
    await click("#update-command");
    assert.match(find("#modal").textContent,/Download Update\?.*breaking changes/s);
    await act("cancel");
    assert.equal(writes.length,1);
    await click("#update-command");
    next=status("Downloading",{busy:true,version:"2.0",metaData:{progress:31.2}});
    await act("admin-accept");
    await waitFor(()=>find("progress"));
    await checkWrite("sendUpdaterCommand","download");
    compare();
    assert.equal(find("progress").getAttribute("value"),"31.2");
    await set(status("Downloading",{version:"2.0",busy:true}));
    assert.equal(find("progress").hasAttribute("value"),false);
    await set(downloaded);
    await click("#update-command");
    assert.match(find("#modal").textContent,/Apply Update\?.*reboot/s);
    await act("cancel");
    assert.equal(writes.length,2);
    next={...downloaded,busy:true};
    await click("#update-command");await act("admin-accept");
    await waitFor(()=>find("#updater-state").textContent.includes("busy"));
    await checkWrite("sendUpdaterCommand","apply");
    compare();
    await set(status("Disabled"));
    assert.equal(find("#update-command"),null);
    await set(status("NoUpdateRequired",{currentVersion:"2.0",changelog:"A new version"}));
    assert.ok(!find(".changelog").hasAttribute("open"));
    await set(status("NoUpdateRequired",{currentVersion:"2.0"}));
    assert.equal(find(".changelog"),null);
    await set(status("Error",{message:"<em>offline</em>"}));
    assert.equal(find("#updater-state em"),null);
    fail="/updater";
    await click("#update-command");
    await waitFor(()=>find("#snacks").textContent.includes("Fixture refused this action"));
    await checkWrite("sendUpdaterCommand","check");
    assert.ok(!find("#update-command").disabled);
    fail="";
    await set({...approval,busy:true});
    await set(approval);
    await click("#update-command");
    data[state]={...approval,version:"3.0"};
    await click("#refresh-updater");
    await waitFor(()=>!find("#modal").open);
    assert.equal(writes.length,4);
}
async function settings(){
    const ntp="/ntpclient/config",clock="/ntpclient/status",network="/networkadvertisement/config";
    await route("/options/connectivity/ntp");
    await waitFor(()=>find("#connection")?.textContent.includes("Time sync disabled"));
    assert.equal(find("#interval").value,"1.5");
    assert.ok(find("#port").disabled);
    await click("#enabled");
    fill("server","https://time.invalid/clock");
    fill("timeout","9");
    data[clock].state={__class:"ValetudoNTPClientEnabledState"};
    slow=ntp;
    await act("save");
    await waitFor(()=>writes.length===1);
    await checkWrite("sendNTPClientConfiguration",{enabled:true,server:"time.invalid",interval:5400000,timeout:9000,port:123});
    fill("server","draft.invalid");
    await waitFor(()=>!find("#save").disabled && find("#connection").textContent.includes("Time sync enabled"));
    assert.equal(find("#server").value,"draft.invalid");
    assert.equal(count(ntp),2);
    assert.equal(count(clock),2);
    slow="";
    data[clock].state={__class:"ValetudoNTPClientSyncedState",offset:0};
    await act("refresh-status");
    await waitFor(()=>find("#connection").textContent.includes("Offset: 0 ms"));
    assert.equal(find("#server").value,"draft.invalid");
    await route("/options/connectivity/networkadvertisement");
    await waitFor(()=>find("#hostname"));
    assert.equal(find("#hostname").value,"unit.local");
    await click("#enabled");
    await act("save");
    await waitFor(()=>count(network)===2);
    await checkWrite("sendNetworkAdvertisementConfiguration",{enabled:false});
    data[state]=downloaded;
    await route("/valetudo/updater");
    await waitFor(()=>find('[data-action="admin-apply"]'));
    await route("/options/valetudo");
    await waitFor(()=>find("#channel")?.value==="github");
    const channel=find("#channel");
    channel.value="github_nightly";
    channel.dispatchEvent(new window.Event("change",{bubbles:true}));
    await waitFor(()=>count("/updater/config")===2&&!channel.disabled);
    await checkWrite("sendUpdaterConfiguration",{updateProvider:"github_nightly"});
    await route("/valetudo/updater");
    await waitFor(()=>find("#updater-state")?.textContent.includes("new channel"));
    assert.equal(find('[data-action="admin-apply"]'),null);
    await checkReads("NTPClientConfiguration","NTPClientStatus","NetworkAdvertisementConfiguration",
        "NetworkAdvertisementProperties","UpdaterConfiguration","UpdaterState");
}
async function backup(){
    await route("/options/valetudo");
    await waitFor(()=>find("#channel")?.value==="github");
    globalThis.HTMLAnchorElement=window.HTMLAnchorElement;
    const previous=window.HTMLAnchorElement.prototype.click;
    const downloads=[];
    window.HTMLAnchorElement.prototype.click=function(){downloads.push({name:this.download,url:this.href})};
    try{
        data["/valetudo/config/customizations"].friendlyName="Updated";
        await act("settings-backup");
        await waitFor(()=>downloads.length===1);
        const result=await fetch(downloads[0].url);
        assert.equal(result.headers.get("content-type"),"application/json");
        assert.match(downloads[0].name,/^ValetudoSettings-synthetic-42-\d{4}-\d\d-\d\dT\d\d-\d\d-\d\d\.json$/);
        assert.deepEqual(await result.json(),{
            customizations:{friendlyName:"Updated"},updater:{updateProvider:"github"},
            ntpClient:data["/ntpclient/config"],networkAdvertisement:{enabled:true}
        });
        await checkReads("ValetudoCustomizations","UpdaterConfiguration","NTPClientConfiguration","NetworkAdvertisementConfiguration");
        delete data["/ntpclient/config"].server;
        await act("settings-backup");
        await waitFor(()=>find("#snacks").textContent.includes("Backup cancelled"));
        assert.equal(downloads.length,1);
        data["/ntpclient/config"].server="time.invalid";
        slow="/ntpclient/config";
        await act("settings-backup");
        await route("/valetudo/about");
        await sleep(450);
        assert.equal(downloads.length,1);
    }finally{window.HTMLAnchorElement.prototype.click=previous}
}
async function race(){
    slow=log;
    await route("/valetudo/log");
    await waitFor(()=>stream&&count(log)===1);
    event(line(4,"INFO","early event"));
    await waitFor(()=>find("#log").textContent.includes("early event"));
    await sleep(420);
    assert.equal(document.querySelectorAll(".logline").length,4);
    assert.equal(find("#log .content").textContent,"connect");
    data[log]=line(5,"DEBUG","snapshot")+"\n"+line(6,"INFO","overlap")+"\n";
    await act("refresh-log");
    await waitFor(()=>count(log)===2);
    event(line(6,"INFO","overlap"));
    event(line(7,"WARN","last event"));
    await waitFor(()=>find("#log").textContent.includes("last event"));
    await sleep(420);
    assert.deepEqual(all(document,"#log .content").map(e=>e.textContent),["snapshot","overlap","last event"]);
}
async function polling(){
    await route("/valetudo/system_information");
    await waitFor(()=>find("#info-runtime button"));
    data[host].hostname="poll-two";
    await waitFor(()=>find("#info-host").textContent.includes("poll-two"),6700);
    assert.equal(count(runtime),1);
    await route("/valetudo/updater");
    await waitFor(()=>find("#update-command"));
    data[state]=approval;
    await waitFor(()=>find(".changelog"),6700);
    assert.equal(count(host),2);
    assert.equal(count(state),2);
    assert.deepEqual(writes,[]);
}
async function failure(){
    fail=runtime;
    await route("/valetudo/system_information");
    await waitFor(()=>find("#info-host .ratio"));
    assert.ok(find("#info-runtime .skeleton"));
    await waitFor(()=>find("#info-runtime").textContent.includes("No runtime information"),9000);
    fail="";
    await click("#refresh-runtime");
    await waitFor(()=>find("#info-runtime button"));
    fail=state;
    await route("/valetudo/updater");
    await waitFor(()=>find("#updater-state")?.textContent.includes("Error loading Updater state"),9000);
    fail="";
    await click("#refresh-updater");
    await waitFor(()=>find("#update-command"));
    fail=level;
    await route("/valetudo/log");
    await waitFor(()=>find("#log-error")?.textContent==="Error loading log",9000);
    fail="";
    await act("refresh-log");
    await waitFor(()=>!find("#log").hidden && find("#log-level").value==="info");
}
try{
    await mount("http://127.0.0.1:"+server.address().port+"/admin/#/valetudo/about");
    await waitFor(()=>find(".about-copy"));
    reference=adminReference(data);
    await ({diagnostics,logs,updater,polling,failure,settings,backup,race})[scenario]();
    assert.deepEqual(unknown,[]);
    assert.equal(writes.length,compared);
    console.log("Admin",scenario,"passed,",reads,"original GETs,",compared,"original PUTs compared");
}catch(error){
    console.error(error,calls,writes);
    process.exitCode=1;
}finally{
    server.close();server.closeAllConnections();process.exit(process.exitCode??0);
}
