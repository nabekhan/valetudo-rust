// Integration with the Rust app's embedded MockValetudoRobot fixture. The
// fixture routes all release requests to updatePeer and simulates a restart
// inside its disposable sandbox. The payload is three non-executable bytes.
import assert from "node:assert/strict";
import {spawn} from "node:child_process";
import {once} from "node:events";
import {createHash} from "node:crypto";
import {createServer} from "node:http";
import {createInterface} from "node:readline";
import {mkdtempDisposableSync,writeFileSync} from "node:fs";
import {resolve} from "node:path";
import {mount,find,waitFor,click,route} from "./environment.mjs";

const payload="abc";
const binary="valetudo-armv7-lowmem.upx";
const responses={
    "/repos/Hypfer/Valetudo/releases":[{draft:false,prerelease:false,url:"https://api.github.com/release",
        tag_name:"next",published_at:"2026-10-30T00:00:00Z",body:"## Fixture release\n\n**Offline only**"}],
    "/release":{assets:[{name:"valetudo_release_manifest.json",browser_download_url:"https://github.com/manifest"},
        {name:binary,browser_download_url:"https://github.com/binary"}]},
    "/manifest":{version:"next",sha256sums:{[binary]:createHash("sha256").update(payload).digest("hex")}},
    "/binary":payload
};
const requests=[];
// Hold the manifest until the browser is watching the log again. The log
// snapshot is cached, so the new record must arrive via named SSE.
const manifest=Promise.withResolvers();
const provider=createServer(async(req,res)=>{
    const path=new URL(req.url,"http://127.0.0.1").pathname;
    requests.push(path);
    if(!Object.hasOwn(responses,path)){res.writeHead(404);return res.end()}
    if(path==="/binary")return res.end(payload);
    if(path==="/manifest")await manifest.promise;
    res.setHeader("Content-Type","application/json");
    res.end(JSON.stringify(responses[path]));
});
provider.listen(0,"127.0.0.1");
await once(provider,"listening");
const tmp=mkdtempDisposableSync(resolve("target/admin-"));
const config=resolve(tmp.path,"settings.json");
writeFileSync(config,JSON.stringify({
    embedded:true,robot:{implementation:"MockValetudoRobot"},
    oobe:{welcomeDialogDismissed:true},networkAdvertisement:{enabled:false},
    ntpClient:{enabled:false,server:"127.0.0.1",port:123,interval:28800000,timeout:10000}
}));
const fixture={updatePeer:"127.0.0.1:"+provider.address().port,phoenix:true,rss:10485760,totalMemory:268435456,capacity:104857600};
const sim=spawn(process.env.VALETUDO_TEST_APP??"../app/target/debug/valetudo",[],{
    env:{PORT:"0",VALETUDO_ASSETS:resolve("target/assets"),TMPDIR:tmp.path,
        VALETUDO_CONFIG_PATH:config,VALETUDO_SERVICE_FIXTURE:JSON.stringify(fixture)},
    stdio:["ignore","ignore","pipe"]
});
const act=name=>click('[data-action="'+name+'"]');
try{
    const [line]=await once(createInterface({input:sim.stderr}),"line");
    const base=line.match(/http:\/\/127\.0\.0\.1:\d+/)?.[0];
    assert.ok(base,line);
    const read=async path=>{
        const res=await fetch(base+"/api/v2/"+path);
        assert.equal(res.status,200,path);
        return res.json();
    };
    // Embedded Mock inherits the original unimplemented Wi-Fi getter.
    // Prove that contract first. Supply only the connected network status
    // required to reach the diagnostics being exercised here.
    const wifi="/api/v2/robot/capabilities/WifiConfigurationCapability";
    const unavailable=await fetch(base+wifi);
    assert.equal(unavailable.status,500);
    assert.match(await unavailable.text(),/not implemented/i);
    let wifiReads=0;
    await mount(base+"/#/valetudo/system_information",undefined,w=>{
        const get=w.fetch.bind(w);
        w.fetch=(input,options)=>{
            if(new URL(input,w.location.href).href===base+wifi && (options?.method??"GET")==="GET"){
                wifiReads++;
                return Promise.resolve(w.Response.json({state:"connected",details:{}}));
            }
            return get(input,options);
        };
    });
    await waitFor(()=>find("#info-runtime button")&&find(".ratio")&&find("#info-robot dd"));
    assert.equal(wifiReads,1);
    assert.ok(find("#info-host").textContent.includes("arm"));
    assert.ok(find('[title="10.00 MiB"]'));
    assert.ok(find("#info-valetudo").textContent.includes((await read("valetudo/version")).release));
    assert.ok(find("#info-robot").textContent.includes((await read("robot")).modelName));
    await act("admin-env");
    assert.equal(document.querySelectorAll("#runtime-detail tbody tr").length,0);
    await act("cancel");
    await route("/valetudo/log");
    await waitFor(()=>find("#log .content")&&find("#log-level")?.value==="info");
    assert.match(find("#log").textContent,/Starting Valetudo/);
    const level=find("#log-level");
    level.value="debug";
    level.dispatchEvent(new window.Event("change",{bubbles:true}));
    await Promise.resolve();
    await waitFor(()=>!level.disabled);
    assert.equal((await read("valetudo/log/level")).current,"debug");
    await route("/valetudo/updater");
    await waitFor(()=>find("#update-command"));
    assert.deepEqual(requests,[]);
    await act("admin-check");
    await waitFor(()=>requests.includes("/manifest"));
    await route("/valetudo/log");
    await waitFor(()=>find("#log .content"));
    assert.ok(!find("#log").textContent.includes("Updater: Check completed"));
    manifest.resolve();
    await waitFor(()=>find("#log").textContent.includes("Updater: Check completed"));
    await route("/valetudo/updater");
    await act("admin-refresh-updater");
    await waitFor(()=>find(".changelog strong"),7500);
    assert.equal(find(".changelog strong").textContent,"Offline only");
    await act("admin-download");
    assert.ok(!requests.includes("/binary"));
    await act("admin-accept");
    await waitFor(()=>find('[data-action="admin-apply"]:not([disabled])'),7500);
    assert.deepEqual(requests,Object.keys(responses));
    await act("admin-apply");
    await act("admin-accept");
    await waitFor(()=>find('[data-action="admin-check"]:not([disabled])'),13000);
    const runtime=await read("system/runtime/info");
    assert.equal(runtime.phoenix.generation,1);
    const events=await read("events");
    assert.ok(events.some(e=>e.__class==="ValetudoUpdatedValetudoEvent"&&e.newVersion==="next"));
    console.log("Mock simulator passed diagnostics, log history, level and SSE, loopback check/download/apply and simulated restart");
}catch(error){
    console.error(error,requests,globalThis.document&&find("#updater-state")?.textContent);
    process.exitCode=1;
}finally{
    manifest.resolve();
    if(sim.exitCode===null){const exited=once(sim,"exit");sim.kill();await exited}
    provider.close();provider.closeAllConnections();
    tmp.remove();
    process.exit(process.exitCode??0);
}
