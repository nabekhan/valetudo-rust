// Only the mock backend is used. MQTT and NTP remain disabled throughout.
import {spawn} from "node:child_process";
import {once} from "node:events";
import {resolve} from "node:path";
import {createInterface} from "node:readline";
import {readFileSync} from "node:fs";
import assert from "node:assert/strict";
import {mount,find,waitFor,click,route,fill} from "./environment.mjs";
const sim=spawn(process.env.VALETUDO_TEST_APP??"../app/target/debug/valetudo",[],{
    env:{PORT:"0",VALETUDO_ASSETS:resolve("target/assets"),TMPDIR:resolve("target")},
    stdio:["ignore","ignore","pipe"]
});
try{
    const [line]=await once(createInterface({input:sim.stderr}),"line");
    const url=line.match(/http:\/\/127\.0\.0\.1:\d+/)?.[0];
    assert.ok(url,line);
    const read=async path=>{
        const res=await fetch(url+"/api/v2/"+path);
        assert.equal(res.status,200,path);
        return res.json();
    };
    const save=async()=>{
        const old=find("#save");
        await click("#save");
        await waitFor(()=>!old.isConnected&&find("#save")?.disabled);
    };
    for(const name of ["keygen.xm","robot.json"]){
        const asset=await fetch(url+"/files/"+name);
        assert.equal(asset.status,200);
        assert.deepEqual(Buffer.from(await asset.arrayBuffer()),readFileSync("target/assets/files/"+name));
    }
    await mount(url+"/#/options/connectivity/mqtt");
    await waitFor(()=>find("#host"));
    if(find("#welcome").open)await click("[data-action=dismiss]");
    await waitFor(()=>!find("#welcome").open);
    assert.equal((await read("valetudo")).welcomeDialogDismissed,true);
    assert.equal(find("#enabled").checked,false);
    fill("host","mqtt://127.0.0.1/path");
    await click("#credentials");await click("#client-cert");
    const secrets=["username","password","certificate","key"];
    for(const id of secrets)fill(id,"synthetic-"+id);
    await save();
    for(const id of secrets)assert.equal(find("#"+id).value,"<redacted>");
    assert.doesNotMatch(document.body.innerHTML,/synthetic-(username|password|key|certificate)/);
    fill("prefix","/demo/test/");await save();
    const cfg=await read("valetudo/config/interfaces/mqtt");
    assert.equal(cfg.enabled,false);
    assert.equal(cfg.connection.host,"127.0.0.1");
    assert.equal(cfg.customizations.topicPrefix,"demo/test");
    const {credentials,clientCertificate}=cfg.connection.authentication;
    for(const value of [credentials.username,credentials.password,clientCertificate.certificate,clientCertificate.key]){
        assert.equal(value,"<redacted>");
    }
    await route("/options/connectivity/ntp");await waitFor(()=>find("#server"));
    assert.ok(find("#server").disabled);
    await click("#enabled");fill("server","127.0.0.1");fill("interval","3");fill("timeout","9");
    await click("#enabled");assert.ok(find("#server").disabled);await save();
    assert.deepEqual(await read("ntpclient/config"),{enabled:false,server:"127.0.0.1",interval:10800000,timeout:9000,port:123});
    await route("/options/connectivity/wifi");await waitFor(()=>find("#page aside"));
    assert.equal(find("#apply"),null);
    const ssid=(await read("robot/capabilities/WifiConfigurationCapability")).details.ssid;
    assert.ok(find("#connection").textContent.includes(ssid));
    await route("/options/valetudo");await click("#edit-name");
    fill("friendly","Loopback Test!");await click("[data-action=save-name]");
    await waitFor(()=>find("#page").textContent.includes("Loopback Test"));
    assert.equal((await read("valetudo/config/customizations")).friendlyName,"Loopback Test");
    const channel=find("#channel");
    channel.value="github_nightly";
    channel.dispatchEvent(new window.Event("change",{bubbles:true}));
    // Let spawn_local start the mutation before sampling the pending state.
    // A loopback write and readback can both finish between 15 ms polls.
    await Promise.resolve();
    await waitFor(()=>channel.disabled||find("#snacks").textContent);
    await waitFor(()=>!channel.disabled);
    assert.equal((await read("updater/config")).updateProvider,"github_nightly");
    await route("/options/connectivity/networkadvertisement");await waitFor(()=>find("#hostname"));
    assert.equal(find("#hostname").value,(await read("networkadvertisement/properties")).zeroconfHostname);
    assert.ok(find("#hostname").disabled);
    await click("#enabled");await click("#enabled");await save();
    assert.equal((await read("networkadvertisement/config")).enabled,false);
    assert.equal(find("#snacks").textContent,"");
    console.log("Mock simulator passed asset serving, welcome, broker redaction, NTP, Wi-Fi, friendly name, channel and discovery checks");
}catch(e){console.error(e,globalThis.document&&find("#snacks")?.textContent);process.exitCode=1}
finally{
    if(sim.exitCode===null){const done=once(sim,"exit");sim.kill();await done}
    process.exit(process.exitCode??0);
}
