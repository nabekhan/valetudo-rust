import {src,originalRequire} from "../original.mjs";
// Exercise the built Wasm under a subdirectory, including readbacks and
// delayed requests. Compare writes with the original axios client offline.
import {createServer} from "node:http";
import {once} from "node:events";
import {readFileSync} from "node:fs";
import {setTimeout as sleep} from "node:timers/promises";
import assert from "node:assert/strict";
import {mount,find,waitFor,click,fill,route} from "./environment.mjs";
import {installCanvas} from "./canvas.mjs";
import {request} from "./controls-reference.mjs";

const ts=originalRequire("typescript");
const scenario=process.argv[2]??"settings";
const source=path=>readFileSync(src+"/"+path,"utf8");
const mqttSource=source("options/connectivity/MQTTConnectivityPage.tsx");
const helpers=mqttSource.slice(mqttSource.indexOf("const sanitizeStringForMQTT"),mqttSource.indexOf("const MQTTConnectivity ="));
const utils=source("utils.ts");
const original=helpers+["extractHostFromUrl","convertBytesToHumans"].map(name=>
    utils.match(new RegExp("function "+name+"[\\s\\S]*?\\n}"))[0]).join("\n");
const oracle=new Function(ts.transpileModule(original,{compilerOptions:{target:ts.ScriptTarget.ES2020}}).outputText+
    "return {sanitizeStringForMQTT,sanitizeConfigBeforeSaving,extractHostFromUrl,convertBytesToHumans}")();
const wifi="/robot/capabilities/WifiConfigurationCapability";
const scan="/robot/capabilities/WifiScanCapability";
const mqtt="/valetudo/config/interfaces/mqtt";
const ntp="/ntpclient/config";
const auth="/valetudo/config/interfaces/http/auth/basic";
const network="/networkadvertisement/config";
const custom="/valetudo/config/customizations";
const updater="/updater/config";
const embedded=scenario==="provision";
const state={
    "/valetudo":{embedded,welcomeDialogDismissed:!embedded},
    "/valetudo/version":{release:"test"},
    "/robot/capabilities":["WifiConfigurationCapability","WifiScanCapability"],
    "/robot":{manufacturer:"test",modelName:"unit"},
    "/events":[],
    [wifi]:embedded?{state:"not_connected"}:{state:"connected",details:{ssid:"<b>Lab</b>",signal:-80,ips:["127.0.0.1","::1"]}},
    [wifi+"/properties"]:{provisionedReconfigurationSupported:scenario!=="limited"},
    [scan]:[],
    [mqtt]:{enabled:false,connection:{host:"broker.invalid",port:1883,tls:{enabled:false,ca:"line1\r\nline2",ignoreCertificateErrors:false},
        authentication:{credentials:{enabled:true,username:"u<&>",password:"<redacted>"},clientCertificate:{enabled:false,key:"<redacted>",certificate:"<redacted>"}}},
        identity:{identifier:""},customizations:{topicPrefix:""},optionalExposedCapabilities:["Legacy","One"]},
    "/mqtt/status":{state:"ready",stats:{connection:{connects:45,disconnects:12,reconnects:8,errors:4},messages:{bytes:{sent:1152,received:3*1024**3},count:{sent:941,received:456}}}},
    "/mqtt/properties":{optionalExposableCapabilities:["One","Two","<i>Third</i>"],defaults:{identity:{identifier:"R1"},customizations:{topicPrefix:"valetudo"}}},
    [ntp]:{enabled:false,server:"time.invalid",port:123,interval:5400000,timeout:5000},
    "/ntpclient/status":{state:{__class:"ValetudoNTPClientErrorState",type:"<bad>",message:"<b>clock</b>"},robotTime:"12:34"},
    [auth]:{enabled:false,username:"<user>",password:""},
    [network]:{enabled:true},
    "/networkadvertisement/properties":{zeroconfHostname:"lab.local"},
    [custom]:{friendlyName:"<em>robot</em>"},
    [updater]:{updateProvider:"github_nightly"},
    "/updater/state":{state:"idle"}
};
const reads=[],writes=[],unexpected=[];
let fail="",delay="",readFailure="",compared=0,loads=0;
const files=[];
const count=path=>reads.filter(p=>p===path).length;
const server=createServer(async(req,res)=>{
    if(["/unit/files/robot.json","/unit/files/keygen.xm"].includes(req.url)){
        files.push(req.url);
        return res.end(readFileSync("target/assets/"+req.url.slice(6)));
    }
    if(req.url==="/unit/"){
        loads++;
        res.setHeader("content-type","text/html");
        return res.end(readFileSync("target/assets/index.html"));
    }
    if(!req.url.startsWith("/unit/api/v2/")){res.writeHead(404);return res.end()}
    const path=req.url.slice("/unit/api/v2".length);
    if(process.env.TRACE_SETUP) console.log(req.method,path);
    if(req.method==="PUT"){
        let raw="";
        for await(const chunk of req)raw+=chunk;
        assert.match(req.headers["content-type"],/^application\/json/);
        const body=JSON.parse(raw);
        writes.push([path,body]);
        if(path===delay)await sleep(220);
        if(path===fail){res.writeHead(400);return res.end("synthetic-secret")}
        if(path==="/valetudo/action"){
            if(body.action==="restoreDefaultConfiguration"){
                state[custom]={friendlyName:""};
                state[updater]={updateProvider:"github"};
                state["/valetudo"].welcomeDialogDismissed=false;
            }else if(body.action==="dismissWelcomeDialog")state["/valetudo"].welcomeDialogDismissed=true;
            else unexpected.push(body);
        }else if(path===wifi){
            state[wifi]={state:"connected",details:{ssid:body.ssid}};
        }else{
            state[path]=structuredClone(body);
            if(path===auth)state[path].password="";
            if(path===mqtt){
                const a=state[path].connection.authentication;
                for(const [obj,key] of [[a.credentials,"password"],[a.clientCertificate,"certificate"],[a.clientCertificate,"key"]]){
                    if(obj[key])obj[key]="<redacted>";
                }
            }
        }
        return res.end();
    }
    reads.push(path);
    if(!(path in state)){unexpected.push(path);res.writeHead(404);return res.end()}
    if(path===readFailure){res.writeHead(401);return res.end("synthetic-secret")}
    if(path===fail){res.writeHead(503);return res.end()}
    if(path===delay)await sleep(220);
    res.setHeader("content-type","application/json");
    res.end(JSON.stringify(state[path]));
});
server.listen(0,"127.0.0.1");
await once(server,"listening");
const act=name=>click('[data-action="'+name+'"]');
const page=async name=>route("/options/connectivity/"+name);
const check=async(method,...args)=>{
    const expected=await request(method,...args);
    await waitFor(()=>writes.length>compared);
    assert.deepEqual(writes[compared++],expected);
};
const changeChannel=value=>{
    const select=find("#channel");
    select.value=value;
    select.dispatchEvent(new window.Event("change",{bubbles:true}));
};
async function settings(){
    await waitFor(()=>find("a[href='#/options/connectivity/mqtt']"));
    assert.deepEqual([...document.querySelectorAll("#page a")].map(a=>a.hash.split("/").pop()),["wifi","mqtt","ntp","networkadvertisement","auth"]);
    await page("mqtt");
    await waitFor(()=>find("#connection")?.textContent.includes("941"));
    for(const size of [1152,3*1024**3])assert.ok(find("#connection").textContent.includes(oracle.convertBytesToHumans(size)));
    assert.equal(find("#password").type,"password");
    assert.equal(find("#password").value,"<redacted>");
    assert.equal(find("#key").textContent,"");
    assert.equal(find("#key").value,"<redacted>");
    assert.equal(find("#username").value,"u<&>");
    assert.equal(find("#page i"),null);
    assert.ok(find("#save").disabled);
    assert.ok(find("#ca").closest("[hidden]"));
    assert.ok(find("#key").closest("[hidden]"));
    assert.equal(find("#preview").textContent,"valetudo/R1/BatteryStateAttribute/level");
    fill("prefix","/");
    assert.equal(find("#preview").textContent,"valetudo/R1/BatteryStateAttribute/level");
    const prefix="/site a/#//+/lab-_/"; const identifier="bot/1.é#-";
    fill("prefix",prefix);fill("identifier",identifier);
    const host="mqtts://broker.invalid/path";
    fill("host",host);fill("port","8883");
    await click("#enabled");await click("#tls");
    assert.equal(find("#ca").closest("[hidden]"),null);
    await click("#ignore");await click("#optional-0");await click("#optional-2");await click("#optional-1");
    const expected=structuredClone(state[mqtt]);
    expected.enabled=true;
    expected.connection.host=oracle.extractHostFromUrl(host);
    expected.connection.port=8883;
    Object.assign(expected.connection.tls,{enabled:true,ignoreCertificateErrors:true});
    expected.customizations.topicPrefix=oracle.sanitizeStringForMQTT(prefix,true).replace(/\/\//g,"/");
    expected.identity.identifier=oracle.sanitizeStringForMQTT(identifier);
    expected.optionalExposedCapabilities=["Legacy","<i>Third</i>","Two"];
    oracle.sanitizeConfigBeforeSaving(expected);
    assert.equal(find("#preview").textContent,expected.customizations.topicPrefix+"/"+expected.identity.identifier+"/BatteryStateAttribute/level");
    await act("save");
    await check("sendMQTTConfiguration",expected);
    await waitFor(()=>count(mqtt)===2&&find("#save").disabled);
    await click("#client-cert");
    fill("certificate","cert\nline");fill("key","synthetic-key");fill("password","synthetic-secret");
    fill("ca","custom\nca");
    expected.connection.tls.ca="custom\nca";
    expected.connection.authentication.credentials.password="synthetic-secret";
    expected.connection.authentication.clientCertificate={enabled:true,certificate:"cert\nline",key:"synthetic-key"};
    await act("visibility");
    assert.equal(find("#password").type,"text");
    assert.doesNotMatch(document.body.innerHTML,/synthetic-secret|synthetic-key/);
    await act("save");await check("sendMQTTConfiguration",expected);
    await waitFor(()=>find("#key").value==="<redacted>");
    assert.equal(find("#password").type,"password");
    fill("identifier","unsaved");
    state["/mqtt/status"].state="lost";
    await act("refresh-status");
    await waitFor(()=>find("#connection").textContent.includes("Connection error"));
    assert.equal(find("#identifier").value,"unsaved");
    await page("ntp");
    await waitFor(()=>find("#interval"));
    assert.match(find("#connection").textContent,/Error: <bad>.*<b>clock<\/b>.*Current robot time: 12:34/);
    assert.equal(find("#connection b"),null);
    for(const id of ["interval","timeout","port","server"])assert.ok(find("#"+id).disabled);
    await click("#enabled");fill("server","https://clock.invalid/t");fill("timeout","8");
    state["/ntpclient/status"].state={__class:"ValetudoNTPClientSyncedState",offset:-5.5};
    await act("save");await check("sendNTPClientConfiguration",{enabled:true,port:123,server:"clock.invalid",interval:5400000,timeout:8000});
    await waitFor(()=>find("#connection").textContent.includes("Offset: -5.5 ms"));
    await page("auth");
    await waitFor(()=>find("#username"));
    assert.equal(find("#username").value,"<user>");
    assert.ok(find("#password").disabled);
    await click("#enabled");fill("username","test");fill("password","synthetic-secret");
    await act("save");await check("sendHTTPBasicAuthConfiguration",{enabled:true,username:"test",password:"synthetic-secret"});
    await waitFor(()=>!find("#password").value);
    await page("networkadvertisement");await waitFor(()=>find("#hostname"));
    assert.equal(find("#hostname").value,"lab.local");
    assert.ok(find("#hostname").disabled&&find("#hostname").readOnly);
    await click("#enabled");await act("save");await check("sendNetworkAdvertisementConfiguration",{enabled:false});
    await route("/options/valetudo");await waitFor(()=>find("#channel"));
    await waitFor(()=>!find("#channel").disabled);
    assert.equal(find("#page em"),null);
    assert.equal(find("#channel").value,"github_nightly");
    changeChannel("github");
    await check("sendUpdaterConfiguration",{updateProvider:"github"});
    await act("edit-name");fill("friendly","A$é b-23"+"a".repeat(32));
    const friendlyName="A b-23"+"a".repeat(18);
    assert.equal(find("#friendly").value,friendlyName);
    await act("save-name");await check("sendValetudoCustomizations",{friendlyName});
    await waitFor(()=>find("#page").textContent.includes(friendlyName));
    await act("restore");await act("cancel");
    assert.equal(writes.length,compared);
    await act("restore");await act("restore-confirm");await check("sendRestoreDefaultConfigurationAction");
    await waitFor(()=>find("#welcome").open);
    assert.equal(find("#welcome").dispatchEvent(new window.Event("cancel",{cancelable:true})),false);
    assert.equal(loads,1);
    await act("dismiss");await check("sendDismissWelcomeDialogAction");
    await waitFor(()=>!find("#welcome").open);
    assert.ok(!find("#page").textContent.includes(friendlyName));
    await route("/options/valetudo/analytics");
    await waitFor(()=>find("#page").textContent.includes("Cool people"));
    assert.equal(document.querySelectorAll("#page > svg").length,3);
    await route("/valetudo/help");await waitFor(()=>find(".general-help"));
    assert.equal(document.querySelectorAll(".general-help h3").length,4);
    assert.equal(find(".general-help a").rel,"noreferrer");
    await route("/valetudo/updater");await act("updater-help");
    assert.match(find("#modal").textContent,/SSH access/);await act("cancel");
}
const wifiBody=ssid=>({ssid,credentials:{type:"wpa2_psk",typeSpecificSettings:{password:"synthetic-secret"}}});
async function provision(){
    await waitFor(()=>find("#networks")?.textContent.includes("No Wi-Fi"));
    state[scan]=["hidden","C","A","B","D","E","A","F","G","H","I","J",""].map((ssid,i)=>({details:{ssid,signal:i===0?undefined:-80+i}}));
    delay=scan;await act("scan");
    assert.match(find("#networks").textContent,/Scanning/);
    await waitFor(()=>find("[data-action=more]"));
    await act("more");await act("more");
    const rows=[...document.querySelectorAll("[data-action=select-network]")];
    assert.equal(rows.length,11);
    assert.match(rows[0].textContent,/^J/);
    assert.match(rows.at(-1).textContent,/unknown/);
    await act("select-network");
    assert.ok(find("#apply").disabled);
    fill("password","synthetic-secret");
    await act("apply");await check("sendWifiConfiguration",wifiBody("J"));
    await waitFor(()=>find("#welcome")?.open);
    await act("hide");
    assert.equal(writes.length,1);
    state[wifi]={state:"not_connected"};
    await page("wifi");await waitFor(()=>find("#ssid"));
    assert.equal(find("#provision"),null);
}
async function limited(){
    await page("wifi");await waitFor(()=>find("#page aside"));
    assert.equal(find("#apply"),null);
    assert.equal(find("#password"),null);
    assert.match(find("#page aside").textContent,/factory-reset/);
    assert.match(find("#connection").textContent,/<b>Lab<\/b>.*-80 dBm.*127.0.0.1.*::1/);
    assert.equal(find("#connection b"),null);
    assert.match(find("#connection use").getAttribute("href"),/SignalWifi1Bar/);
    state[wifi]={state:"unknown"};
    await act("refresh-status");await waitFor(()=>find("#connection").textContent.includes("Unknown"));
}
async function errors(){
    await page("wifi");await waitFor(()=>find("#ssid"));
    fill("ssid","new");fill("password","synthetic-secret");
    await act("apply");await act("cancel");assert.equal(writes.length,0);
    fail=wifi;delay=wifi;
    await act("apply");await act("wifi-confirm");
    await check("sendWifiConfiguration",wifiBody("new"));
    assert.ok(find("#apply").disabled);
    fill("ssid","next");assert.ok(find("#apply").disabled);
    await waitFor(()=>find("#snacks").textContent.includes("HTTP 400"));
    assert.doesNotMatch(document.body.innerHTML,/synthetic-secret/);
    fail=delay="";
    await act("apply");await act("wifi-confirm");await check("sendWifiConfiguration",wifiBody("next"));
    await waitFor(()=>find("#connection").textContent.includes("next"));
    assert.ok(find("#modal").open);
    assert.equal(find("#modal").dispatchEvent(new window.Event("cancel",{cancelable:true})),false);
    await page("mqtt");await waitFor(()=>find("#identifier"));
    fail=delay=mqtt;
    const expected=structuredClone(state[mqtt]);expected.identity.identifier="bad";
    fill("identifier","bad");await act("save");await check("sendMQTTConfiguration",expected);
    assert.ok(find("#save").disabled);
    await waitFor(()=>find("#snacks").textContent.includes("updating MQTT"));
    assert.equal(find("#identifier").value,"");
    assert.ok(find("#save").disabled);
    fail="";fill("identifier","edit");expected.identity.identifier="edit";
    await act("save");await check("sendMQTTConfiguration",expected);
    fill("identifier","during");assert.ok(find("#save").disabled);
    await waitFor(()=>!find("#save").disabled);
    assert.equal(find("#identifier").value,"during");
    delay="";await page("auth");await waitFor(()=>find("#username"));
    fail=auth;await click("#enabled");await act("save");
    await check("sendHTTPBasicAuthConfiguration",{enabled:true,username:"<user>",password:""});
    await waitFor(()=>find("#snacks").textContent.includes("updating HTTP Basic Auth"));
    assert.ok(find("#save").disabled);assert.equal(count(auth),1);
    fail="/networkadvertisement/properties";
    await page("networkadvertisement");
    await waitFor(()=>find("#page .error"),9500);
    assert.equal(count(fail),4);assert.equal(find("#save"),null);
    fail="";await act("retry");await waitFor(()=>find("#hostname"));
}
async function transactions(){
    delay=updater;
    await route("/options/valetudo");await waitFor(()=>find("#channel"));
    assert.ok(find("#channel").disabled);
    assert.equal(find("#channel").value,"");
    await waitFor(()=>!find("#edit-name").disabled);
    await waitFor(()=>!find("#channel").disabled);
    fail=updater;
    changeChannel("github");
    await check("sendUpdaterConfiguration",{updateProvider:"github"});
    assert.ok(find("#channel").disabled);
    await waitFor(()=>!find("#channel").disabled);
    assert.equal(find("#channel").value,"github_nightly");
    delay=custom;fail="";
    await act("edit-name");fill("friendly","New name");await act("save-name");
    await check("sendValetudoCustomizations",{friendlyName:"New name"});
    assert.ok(find("#edit-name").disabled);
    await page("mqtt");await waitFor(()=>find("#identifier"));
    delay=mqtt;
    const expected=structuredClone(state[mqtt]);
    expected.connection.authentication.credentials.password="synthetic-secret";
    fill("password","synthetic-secret");
    await act("save");
    await check("sendMQTTConfiguration",expected);
    fill("identifier","new-draft");
    assert.ok(find("#save").disabled);
    await waitFor(()=>!find("#save").disabled);
    assert.equal(find("#password").value,"<redacted>");
    assert.equal(find("#identifier").value,"new-draft");
    assert.ok(!find("#friendly"),"Navigating must remove the previous editor");
    delay="";
    await page("auth");await waitFor(()=>find("#password"));
    readFailure=auth;
    await click("#enabled");fill("password","synthetic-secret");
    await act("visibility");await act("save");
    await check("sendHTTPBasicAuthConfiguration",{enabled:true,username:"<user>",password:"synthetic-secret"});
    await waitFor(()=>find("#password")?.value==="");
    assert.equal(find("#password").type,"password");
    assert.ok(find("#save").disabled);
    await waitFor(()=>find("#page .error"),9600);
    assert.equal(count(auth),5);
    assert.doesNotMatch(document.body.innerHTML,/synthetic-secret/);
    readFailure="";await act("retry");await waitFor(()=>find("#password"));
    assert.equal(find("#password").value,"");
    assert.ok(find("#enabled").checked);
    await route("/options/valetudo");await waitFor(()=>!find("#edit-name")?.disabled);
    fail="/valetudo/action";
    await act("restore");await act("restore-confirm");
    await check("sendRestoreDefaultConfigurationAction");
    await waitFor(()=>find("#snacks").textContent.includes("Config Restore"));
    assert.ok(!find("#restore").disabled);
    assert.equal(loads,1);
}
async function polling(){
    await page("mqtt");await waitFor(()=>find("#prefix"));
    fill("prefix","draft");
    state["/mqtt/status"].state="init";
    await waitFor(()=>find("#connection").textContent.includes("Connecting/Reconfiguring"),6500);
    assert.equal(find("#prefix").value,"draft");
    assert.equal(count(mqtt),1);assert.equal(count("/mqtt/status"),2);
    await page("ntp");await waitFor(()=>find("#interval"));
    state["/ntpclient/status"].state={__class:"ValetudoNTPClientDisabledState"};
    await waitFor(()=>find("#connection").textContent.includes("Time sync disabled"),6500);
    assert.equal(count("/mqtt/status"),2);assert.equal(count(ntp),1);
}
async function activation(){
    await route("/valetudo/ai");await waitFor(()=>find("#prompt"));
    fill("prompt"," AprilFools ");await act("send");
    assert.equal(find("#prompt").value,"");
    await route("/options/valetudo");await act("activation-open");
    assert.ok(find("#activate").disabled);
    fill("license-key","wrong");
    await act("activation-manual");
    assert.match(find("#key-note").textContent,/Invalid checksum/);
    if(scenario==="license"){
        fill("license-key"," 00000-00000-00000-00000-00000 ");
        await act("activation-manual");assert.deepEqual(files,[]);
    }else{
        await act("activation-cloud");
        assert.match(find("#cloud-state").textContent,/Handshaking/);
        await waitFor(()=>find("[data-action=activation-play]"),4000);
        await act("activation-play");await waitFor(()=>find("#wireframe"));
        const canvas=find("#wireframe");
        await waitFor(()=>canvas.width===window.innerWidth);
        const pixels=canvas.getContext("2d").getImageData(0,0,canvas.width,canvas.height).data;
        assert.ok(pixels.filter((value,index)=>index%4!==3&&value>30).length>1000);
        assert.ok(find("#exit").hidden);
        await act("activation-mute");assert.equal(find("#mute").getAttribute("aria-pressed"),"true");
        const start=Date.now();
        await waitFor(()=>!find("#exit").hidden,16000);
        assert.ok(Date.now()-start>12000);
        await act("activation-exit");
    }
    assert.equal(window.localStorage.getItem("aprilfools-valetudo-activation"),"true");
    assert.equal(find("#keygen"),null);
    assert.match(find("#activation").textContent,/Activated with a digital license/);
    await act("activation-open");
    assert.match(find("#modal").textContent,/Hackerman/);
    await act("activation-play");await waitFor(()=>find("#exit")&&!find("#exit").hidden);
    await act("activation-exit");
    assert.deepEqual(files.sort(),["/unit/files/keygen.xm","/unit/files/robot.json"]);
    assert.equal(find("#keygen"),null);
}
try{
    await mount("http://127.0.0.1:"+server.address().port+"/unit/#/options/connectivity",undefined,
        w=>{
            w.addEventListener("error",e=>console.error("Window error",e.error));
            installCanvas(w,{width:700,height:560,dpr:1,top:0,left:0});
        });
    if(!embedded)await waitFor(()=>find(".heading"));
    await ({settings,provision,limited,errors,transactions,polling,activation,license:activation})[scenario]();
    assert.equal(writes.length,compared);
    assert.deepEqual(unexpected,[]);
    console.log("Setup",scenario,reads.length,"reads,",compared,"original client writes matched");
}catch(error){
    console.error(error,reads,find("#wireframe")?.width,find("#exit")?.outerHTML);process.exitCode=1;
}finally{server.close();server.closeAllConnections();process.exit(process.exitCode??0)}
