// Embedded Mock has no firmware Wi-Fi getter. Both UIs must stop at Reload.
import assert from "node:assert/strict";
import {writeFile} from "node:fs/promises";
import {simulator} from "./loopback.mjs";
import {root} from "./original.mjs";

const engine=process.argv[2];
assert.ok(["chrome","webkit"].includes(engine));
const {browser}=await import("./"+engine+".mjs");
const path="/api/v2/robot/capabilities/WifiConfigurationCapability";
async function check(url){
    const status=(await fetch(url+path)).status;
    assert.equal(status,500);
    return browser(async({call,until,evaluate,requests,errors})=>{
        await call("Emulation.setDeviceMetricsOverride",{width:1200,height:864,mobile:false,deviceScaleFactor:1});
        await call("Page.navigate",{url:url+"/#/valetudo/system_information"});
        await until('document.body.textContent.includes("Something went wrong.") && [...document.querySelectorAll("button")].some(b=>b.textContent.trim()==="Reload")',16000);
        const reads=requests.filter(r=>r.method==="GET" && r.path===path).length;
        const writes=requests.filter(r=>r.method!=="GET").length;
        const diagnostics=await evaluate('!!document.querySelector("#info-host")');
        assert.deepEqual(errors.filter(e=>!e.includes("server responded with a status of 500")),[]);
        console.log(engine,reads,"failed Wi-Fi status reads,",writes,"writes, Reload shown");
        assert.equal(reads,4);
        assert.equal(writes,0);
        assert.equal(diagnostics,false);
        return {status,reads,writes,reload:true};
    });
}
const original=await simulator(root+"/frontend/build",check,{embeddedMock:true});
const rust=await simulator("target/assets",check,{embeddedMock:true});
assert.deepEqual(rust,original);
await writeFile("target/"+engine+"-wifi.json",JSON.stringify({original,rust}));
