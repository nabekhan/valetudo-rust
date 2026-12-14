import assert from "node:assert/strict";
import {createServer} from "node:http";
import {readFileSync,writeFileSync} from "node:fs";
import {once} from "node:events";
import {setTimeout as sleep} from "node:timers/promises";
import {mount,find,waitFor,click,fill,route} from "./environment.mjs";

const scenario=process.argv[2]??"shell";
const provision=scenario==="wifi";
const auth="/valetudo/config/interfaces/http/auth/basic";
const wifi="/robot/capabilities/WifiConfigurationCapability";
const attrs="/robot/state/attributes";
const map="/robot/state/map";
const log="/valetudo/log/content";
const persist="/robot/capabilities/PersistentMapControlCapability";
const name="/valetudo/config/customizations";
const mqtt="/valetudo/config/interfaces/mqtt";
const data={
    "/robot/capabilities":["BasicControl","WifiScan","WifiConfiguration","PersistentMapControl","MappingPass","HighResolutionManualControl","Duststreaming"].map(c=>c+"Capability"),
    "/robot":{manufacturer:"Synthetic",modelName:"Model <foo>"},
    "/valetudo":{embedded:provision,welcomeDialogDismissed:false},
    "/valetudo/version":{release:"test-version"},
    [wifi]:{state:provision?"not_connected":"connected",details:{ssid:"Synthetic"}},
    [wifi+"/properties"]:{provisionedReconfigurationSupported:true},
    "/robot/capabilities/WifiScanCapability":["a","b","c","d","e","f","g","a","<img onerror=bad>",""].map((ssid,i)=>({details:{ssid,signal:i-80}})),
    [attrs]:[{__class:"StatusStateAttribute",value:"idle"}],
    [map]:{metaData:{version:2,nonce:"synthetic"},pixelSize:5,size:{x:100,y:100},entities:[],layers:[]},
    "/valetudo/log/level":{current:"info",presets:["info","debug"]},
    [log]:"Log start\n",
    [auth]:{enabled:false,username:"robot",password:"REDACTED"},
    [persist]:{enabled:false},
    [name]:{friendlyName:"Example"},
    "/updater/config":{updateProvider:"github"},
    "/valetudo/config/duststreaming":{enabled:false},
    "/robot/capabilities/DuststreamingCapability/properties":{duststreamerInstalled:false},
    "/robot/properties":{firmwareVersion:"fixture"},
    "/system/host/info":{hostname:"simulator"},
    "/system/runtime/info":{execPath:"/test/valetudo"},
    "/events":[{id:"synthetic",__class:"PendingMapChangeValetudoEvent",processed:false}],
    "/ntpclient/config":{enabled:true,server:"test.invalid",interval:7200000,timeout:10000,port:123},
    "/ntpclient/status":{state:{__class:"ValetudoNTPClientSyncedState"}},
    "/networkadvertisement/config":{enabled:true},
    "/networkadvertisement/properties":{zeroconfHostname:"unit.local"},
    [mqtt]:{enabled:false,connection:{host:"test.invalid",port:1883,tls:{enabled:false,ca:"",ignoreCertificateErrors:false},authentication:{credentials:{enabled:true,username:"<redacted>",password:"<redacted>"},clientCertificate:{enabled:false,key:"<redacted>",certificate:"<redacted>"}}},identity:{identifier:"a"},customizations:{topicPrefix:"test"},optionalExposedCapabilities:[]},
    "/mqtt/status":{state:"disconnected"},
    "/mqtt/properties":{defaults:{identity:{identifier:"default"},customizations:{topicPrefix:"valetudo"}},optionalExposableCapabilities:["SpeakerVolumeControlCapability"]}
};
if(scenario==="fallback"){
    data["/robot/capabilities"]=["BasicControlCapability","WifiConfigurationCapability"];
    data["/valetudo"].embedded=true;
}
const calls=[],writes=[],streams=new Map(),unknown=[];
let commit="one",documentLoads=0,releaseLog;
const count=key=>calls.filter(c=>c===key).length;
const stream=(key,event,payload)=>streams.get(key)?.write("event: "+event+"\ndata: "+payload+"\n\n");
const server=createServer(async(req,res)=>{
    const url=new URL(req.url,"http://127.0.0.1");
    if(url.pathname==="/test/"){
        documentLoads++;
        res.setHeader("Content-Type","text/html");
        return res.end(readFileSync("target/assets/index.html"));
    }
    if(!url.pathname.startsWith("/test/api/v2/")){res.writeHead(404);return res.end()}
    const path=url.pathname.slice("/test/api/v2".length);
    calls.push(path);
    res.setHeader("X-Valetudo-Commit-Id",commit);
    if(path.endsWith("/sse")){
        const key=path.slice(0,-4);
        if(scenario==="reconnect"&&key===attrs&&count(path)===1){res.writeHead(503);return res.end()}
        res.setHeader("Content-Type","text/event-stream");
        res.write("retry: 100\n\n");
        streams.set(key,res);
        res.on("close",()=>{if(streams.get(key)===res)streams.delete(key)});
        if(key===attrs){
            res.write("id: 42\n");
            stream(attrs,"StateAttributesUpdated",JSON.stringify([{__class:"StatusStateAttribute",value:"cleaning"}]));
        }
        return;
    }
    if(req.method==="PUT"){
        let raw="";
        for await(const b of req)raw+=b;
        assert.match(req.headers["content-type"],/^application\/json/);
        const body=JSON.parse(raw);
        writes.push([path,body]);
        if(path==="/valetudo/action"&&body.action==="dismissWelcomeDialog")data["/valetudo"].welcomeDialogDismissed=true;
        else if(path==="/events/synthetic/interact")data["/events"][0].processed=true;
        else if(path===persist)data[persist].enabled=body.action==="enable";
        else if(path===auth)data[auth]={...body,password:"REDACTED"};
        else if(path!==wifi)data[path]=body;
        return res.end();
    }
    if(path===attrs)await sleep(300);
    if(scenario==="log-range"&&path===log){
        const bytes=Buffer.from(data[log]);
        if(count(log)===3){
            assert.equal(req.headers.range,undefined);
        }else{
            assert.equal(req.headers.range,"bytes=-262145");
            if(bytes.length<262145){res.writeHead(500,{"Content-Range":"bytes */"+bytes.length});return res.end()}
            res.writeHead(206,{"Content-Type":"text/plain"});
            return res.end(bytes.subarray(-262145));
        }
    }
    if(scenario==="log-window"&&path===log&&count(log)>1){
        await new Promise(resolve=>{releaseLog=resolve});
        releaseLog=undefined;
    }
    if(path==="/robot/capabilities"&&scenario==="failure"){res.writeHead(401);return res.end()}
    if(!(path in data)){unknown.push(path);res.writeHead(404);return res.end()}
    res.setHeader("Content-Type",path===log?"text/plain":"application/json");
    res.end(path===log?data[path]:JSON.stringify(data[path]));
});
server.listen(0,"127.0.0.1");
await once(server,"listening");
const base="http://127.0.0.1:"+server.address().port+"/test/";
const act=a=>click("[data-action='"+a+"']");
const last=()=>writes.at(-1);
async function provisionTest(){
    await waitFor(()=>find("#facts")?.textContent.includes("Synthetic")&&find("[data-action=more]"));
    assert.equal(find("#bar"),null);
    assert.equal(document.querySelectorAll("[data-action=select-network]").length,5);
    assert.equal(find("#networks img"),null);
    await act("more");
    assert.equal(document.querySelectorAll("[data-action=select-network]").length,8);
    await act("select-network");
    assert.equal(find("#ssid").value,"<img onerror=bad>");
    assert.ok(find("#apply").disabled);
    fill("password","test-pass");
    await act("visibility");
    assert.equal(find("#password").type,"text");
    await act("apply");
    await waitFor(()=>find("#modal")?.open);
    assert.deepEqual(last(),[wifi,{ssid:"<img onerror=bad>",credentials:{type:"wpa2_psk",typeSpecificSettings:{password:"test-pass"}}}]);
    assert.ok(count(wifi)>=3);
    assert.equal(count("/events"),0);
}
async function shellTest(){
    await waitFor(()=>find("#welcome")?.open&&find("#status")?.textContent==="cleaning");
    await sleep(350);
    assert.equal(find("#status").textContent,"cleaning","older GET must not replace the newer SSE");
    assert.equal(count(wifi),0,"non-embedded startup skips wifi");
    assert.equal(find("html").getAttribute("data-theme"),"dark");
    assert.ok(find("#nav a[href='#/robot/manual_control']"));
    assert.equal(find("#nav a[href='#/robot/camera']"),null);
    assert.equal(find("[data-action=cleanup]"),null);
    assert.ok(find("[data-action=start]").disabled);
    assert.ok(!find("[data-action=pause]").disabled);
    await click("#persistent");
    await waitFor(()=>data[persist].enabled);
    await click("#persistent");
    await act("cancel");
    assert.equal(writes.length,1);
    await act("mapping");
    assert.equal(writes.length,1);
    await act("start-mapping");
    assert.deepEqual(last(),["/robot/capabilities/MappingPassCapability",{action:"start_mapping"}]);
    await act("dismiss");
    await waitFor(()=>!find("#welcome").open);
    assert.equal(count("/valetudo"),2);
    await act("mobile");
    assert.equal(find("#mobile").getAttribute("aria-expanded"),"true");
    await act("mobile");
    assert.equal(find("#mobile").getAttribute("aria-expanded"),"false");
    await act("events");
    await click("[data-response=yes]");
    await waitFor(()=>find("#badge").textContent==="");
    assert.deepEqual(last(),["/events/synthetic/interact",{interaction:"yes"}]);
    await act("events-close");
    await act("menu");
    await click("#dark");
    assert.equal(window.localStorage.getItem("palette-mode"),'"light"');
    await click("#nav a[href='#/options/connectivity']");
    await route("/");
    assert.equal(count(attrs+"/sse"),1);
    await route("/options/connectivity/auth");
    await waitFor(()=>find("#password"));
    assert.ok(find("#password").disabled);
    assert.ok(find("#save").disabled);
    await click("#enabled");
    fill("username","demo");
    fill("password","synthetic only");
    await act("save");
    await waitFor(()=>find("#password")?.value==="REDACTED");
    assert.deepEqual(last(),[auth,{enabled:true,username:"demo",password:"synthetic only"}]);
    assert.equal(document.body.innerHTML.includes("synthetic only"),false);
    assert.ok(find("#save").disabled);
    await route("/options/connectivity/ntp");
    await waitFor(()=>find("#timeout"));
    assert.equal(find("#interval").value,"2");
    fill("server","https://test.invalid/path");
    fill("timeout","15");
    await act("save");
    assert.deepEqual(last(),["/ntpclient/config",{enabled:true,server:"test.invalid",interval:7200000,timeout:15000,port:123}]);
    await route("/options/connectivity/mqtt");
    await waitFor(()=>find("#prefix"));
    fill("prefix","/site//lab+#/");
    await click("#optional-0");
    await act("save");
    assert.equal(last()[1].customizations.topicPrefix,"site/lab");
    assert.deepEqual(last()[1].optionalExposedCapabilities,["SpeakerVolumeControlCapability"]);
    assert.equal(last()[1].connection.authentication.credentials.password,"<redacted>");
    assert.equal(last()[1].connection.authentication.credentials.username,"<redacted>");
    assert.equal(last()[1].connection.authentication.clientCertificate.key,"<redacted>");
    assert.equal(last()[1].connection.authentication.clientCertificate.certificate,"<redacted>");
    await route("/options/connectivity/networkadvertisement");
    await waitFor(()=>find("#hostname"));
    assert.ok(find("#hostname").disabled);
    await click("#enabled");
    await act("save");
    assert.deepEqual(last(),["/networkadvertisement/config",{enabled:false}]);
    await route("/options/valetudo");
    await act("edit-name");
    fill("friendly","Tést! 42-😀");
    await act("save-name");
    await waitFor(()=>data[name].friendlyName==="Tst 42-");
    await act("camera");
    assert.ok(find("#consent").disabled);
    await act("cancel");
    await route("/valetudo/log");
    await waitFor(()=>find("#log")?.textContent.includes("Log start")&&streams.has(log));
    stream(log,"LogMessage","<b>raw line</b>");
    await waitFor(()=>find("#log")?.textContent==="Log start\n<b>raw line</b>");
    assert.equal(find("#log b"),null);
    fill("log-filter","RAW");
    assert.equal(find("#log").textContent,"<b>raw line</b>");
    fill("log-filter","");
    assert.ok(find("[data-action=refresh-log]"));
    await waitFor(()=>!streams.has(attrs)&&!streams.has(map));
    await route("/robot/camera");
    await waitFor(()=>window.location.hash==="#/"&&find("#status"));
    await waitFor(()=>!streams.has(log));
    assert.equal(count("/robot/capabilities"),1);
    assert.equal(count(attrs+"/sse"),2);
    await route("/valetudo/ai");
    await waitFor(()=>find("#chat p"));
    fill("prompt","bye");
    await act("send");
    await waitFor(()=>find("#send")?.textContent==="Reset");
    await route("/options/connectivity/auth");
    assert.equal(count(auth),3);
    commit="two";
    await route("/valetudo/system_information");
    await waitFor(()=>documentLoads>1);
}
try{
    await mount(base,"dark");
    if(scenario==="log-range"){
        const view=()=>find("#log")?.textContent??"";
        await waitFor(()=>find("#welcome")?.open);
        await act("hide");
        data[log]="🧹".repeat(80000)+"\n[2026-12-12T10:11:01.123Z] [INFO] end of log";
        await route("/valetudo/log");
        await waitFor(()=>view().includes("end of log"));
        assert.ok(!view().includes("🧹"));
        data[log]="[2026-12-12T10:11:02.123Z] [INFO] rotated";
        await act("refresh-log");
        await waitFor(()=>view().includes("rotated"));
        assert.equal(count(log),3);
    }else if(scenario==="log-window"){
        const view=()=>find("#log")?.textContent??"";
        const open=()=>route("/valetudo/log");
        const line=text=>"[2026-12-12T10:11:01.123Z] [INFO] "+text;
        await waitFor(()=>find("#welcome")?.open);
        await act("hide");
        data[log]=line("old")+"\n"+line("x".repeat(190000))+"\n"+line("retained");
        await open();
        await waitFor(()=>view().includes("retained")&&streams.has(log));
        stream(log,"LogMessage",line("y".repeat(80000)+"latest"));
        await waitFor(()=>view().endsWith("latest"));
        assert.equal(find("#log").childElementCount,2);
        assert.ok(view().includes("retained"));
        fill("log-filter","old");
        assert.equal(view(),"");
        fill("log-filter","");
        data[log]=line("fresh history");
        await act("refresh-log");
        await waitFor(()=>releaseLog);
        await route("/valetudo/about");
        stream(log,"LogMessage",line("between routes"));
        await open();
        await waitFor(()=>view().includes("between routes"));
        releaseLog();
        await waitFor(()=>view().includes("fresh history"));
        assert.equal(view().split("between routes").length,2);
        assert.equal(count(log),2);
        assert.equal(count(log+"/sse"),1);
        await act("refresh-log");
        await waitFor(()=>releaseLog);
        stream(log,"LogMessage","🧹".repeat(70000)+"tail");
        await waitFor(()=>view().endsWith("tail"));
        releaseLog();
        await waitFor(()=>!releaseLog);
        await route("/valetudo/about");
        await waitFor(()=>!streams.has(log));
        await open();
        await waitFor(()=>view().endsWith("tail"));
        assert.ok(view().startsWith("🧹")&&Buffer.byteLength(view())<=256*1024);
        assert.equal(count(log),3);
    }else if(scenario==="cache"){
        // Real TanStack browser retention interval, without replacing clocks.
        await waitFor(()=>find("#welcome")?.open);
        await act("hide");
        const network="/networkadvertisement/config";
        const openAuth=async()=>{
            await route("/options/connectivity/auth");
            await waitFor(()=>find("#username"));
        };
        const openNetwork=async()=>{
            await route("/options/connectivity/networkadvertisement");
            await waitFor(()=>find("#hostname"));
        };
        await openAuth();
        await openNetwork();
        await openAuth();
        assert.equal(count(auth),1);
        await openNetwork();
        assert.equal(count(network),1);
        data[auth].username="updated while away";
        const start=performance.now();
        await sleep(301000);
        await openAuth();
        assert.equal(count(auth),2);
        assert.equal(find("#username").value,"updated while away");
        await openNetwork();
        assert.equal(count(network),1);
        assert.equal(count("/robot/capabilities"),1);
        assert.equal(count("/valetudo"),1);
        assert.deepEqual(writes,[]);
        writeFileSync("target/cache.json",JSON.stringify({
            elapsedMs:Math.round(performance.now()-start),authReads:count(auth),activeNetworkReads:count(network),
            refreshed:true,writes:writes.length
        }));
    }else if(scenario==="assistant"){
        const {assistant}=await import("./assistant.mjs");
        await assistant();
        assert.deepEqual(writes,[]);
    }else if(provision)await provisionTest();
    else if(scenario==="fallback"){
        await waitFor(()=>find("#welcome")?.open);
        assert.equal(find("#provision"),null);
        assert.equal(find("[data-action=mapping]"),null);
        assert.equal(find("#nav a[href='#/options/map_management']"),null);
        assert.ok(![...document.querySelectorAll("#nav h3")].some(h=>h.textContent==="Robot"));
        await act("cleanup");
        assert.equal(writes.length,0);
        await act("start-cleanup");
        assert.deepEqual(last(),["/robot/capabilities/BasicControlCapability",{action:"start"}]);
        await act("hide");
        assert.equal(writes.length,1);
        await route("/options/connectivity/wifi");
        await waitFor(()=>find("#ssid"));
        fill("ssid","Synthetic");
        fill("password","second-network");
        await act("apply");
        assert.equal(writes.length,1);
        await act("wifi-confirm");
        assert.deepEqual(last(),[wifi,{ssid:"Synthetic",credentials:{type:"wpa2_psk",typeSpecificSettings:{password:"second-network"}}}]);
        assert.ok(find("#modal").open);
        assert.match(find("#modal h2").textContent,/New Wifi/);
        assert.equal(find("#provision"),null);
    }
    else if(scenario==="failure"){
        await waitFor(()=>find("[data-action=reload]"),10500);
        assert.equal(count("/robot/capabilities"),4);
        assert.equal(count("/valetudo"),0);
    }else if(scenario==="reconnect"){
        await waitFor(()=>count(attrs+"/sse")===2&&find("#status")?.textContent==="cleaning",34000);
        streams.get(attrs).end();
        await waitFor(()=>count(attrs+"/sse")===3);
        stream(attrs,"StateAttributesUpdated",'[{"__class":"StatusStateAttribute","value":"returning"}]');
        await waitFor(()=>find("#status").textContent==="returning");
        assert.deepEqual(writes,[]);
        writeFileSync("target/reconnect.json",JSON.stringify({
            firstResponse:503,connections:count(attrs+"/sse"),writes:writes.length,final:find("#status").textContent
        }));
    }else await shellTest();
    assert.deepEqual(unknown,[]);
    console.log(scenario,"passed",calls.length,"API requests,",writes.length,"mutations");
}catch(e){console.error(e,calls);process.exitCode=1}
finally{server.close();server.closeAllConnections();process.exit(process.exitCode??0)}
