import {press as hit} from "./press.mjs";
// Real browser comparison. Run from rust/browser with both release UIs built.
import assert from "node:assert/strict";
import {writeFile} from "node:fs/promises";
const webkit=process.argv.includes("--webkit");
const {browser}=await import(webkit?"./webkit.mjs":"./chrome.mjs");
import {simulator} from "./loopback.mjs";

async function exercise(url,rust,mobile){
    if(rust){
        const wasm=await fetch(url+"/valetudo_bg.wasm");
        assert.equal(wasm.headers.get("content-type"),"application/wasm");
        assert.ok(WebAssembly.validate(await wasm.arrayBuffer()));
    }
    const name=(webkit?"webkit-":"")+(rust?"rust":"original")+(mobile?"-mobile":"-desktop");
    return browser(async({call,evaluate,until,click,errors,requests,events})=>{
        const width=mobile?390:1200,height=mobile?844:864;
        await call("Emulation.setDeviceMetricsOverride",{width,height,mobile,deviceScaleFactor:mobile?2:1});
        await call("Emulation.setTouchEmulationEnabled",{enabled:mobile});
        await call("Emulation.setEmulatedMedia",{features:[{name:"prefers-color-scheme",value:"light"}]});
        const capture=async page=>{
            const {data}=await call("Page.captureScreenshot",{format:"png"});
            await writeFile("target/"+name+"-"+page+".png",Buffer.from(data,"base64"));
        };
        const press=selector=>hit({call,evaluate,until},mobile,selector);
        await call("Page.navigate",{url});
        await until('[...document.querySelectorAll("button")].some(b=>b.textContent==="Hide")');
        await evaluate('[...document.querySelectorAll("button")].find(b=>b.textContent==="Hide").click()');
        await until('!document.querySelector(\'dialog[open],[role="dialog"]\')');
        await until(`(()=>{
            const c=document.querySelector("canvas");
            return c && c.width!==300 && c.getContext("2d").getImageData(c.width/2,c.height/2,1,1).data[3]>0;
        })()`);
        if(rust)await until("document.querySelector('#bar h1') && document.querySelector('#map')?.width>0");
        const dimensions=await evaluate(`(()=>{
            const c=document.querySelector("canvas");
            return [c.clientWidth,c.clientHeight,c.width,c.height];
        })()`);
        await capture("home");
        const toggle=rust?"#mobile":'main svg[width="200"]';
        if(mobile){
            await press(toggle);
            await until("document.querySelector('canvas').clientWidth===0");
            await until(`document.querySelector('${toggle}').getBoundingClientRect().bottom>innerHeight-68`);
            await capture("controls");
        }
        const status=rust?"#status":".MuiTypography-overline";
        const states=[];
        const state=async value=>{
            await until(`document.querySelector('${status}')?.textContent.startsWith('${value}')`);
            states.push(value);
        };
        await state("docked");
        const group=rust?"#commands":".MuiButtonGroup-root";
        await press(group+" button:first-child");
        await state("cleaning");
        await until("document.querySelector('"+group+" button:nth-child(2)')?.disabled===false");
        const basic="/api/v2/robot/capabilities/BasicControlCapability";
        const response=await fetch(url+basic,{method:"PUT",headers:{"Content-Type":"application/json"},body:JSON.stringify({action:"pause"})});
        assert.equal(response.status,200);
        await state("paused");
        assert.ok(events.includes("StateAttributesUpdated"));
        await press(group+" button:nth-child(3)");
        await state("idle");
        const writes=requests.filter(r=>r.method==="PUT").map(r=>[r.path,JSON.parse(r.postData)]);
        assert.deepEqual(writes,[[basic,{action:"start"}],[basic,{action:"stop"}]]);
        if(mobile){
            await press(toggle);
            await until("document.querySelector('canvas').clientWidth===innerWidth");
        }
        await press('[aria-label="menu"]');
        await until('document.querySelectorAll(\'a[href^="#/"]\').length>5');
        const menu=await evaluate(`[...document.querySelectorAll('a[href^="#/"]')].map(a=>[a.hash,a.textContent.trim()])`);
        await click('a[href="#/options/connectivity"]');
        await click('a[href="#/options/connectivity/auth"]');
        await until("document.querySelector('main input[type=password]')");
        if(rust)await until("document.querySelector('#enabled')");
        assert.equal(await evaluate("document.title"),"Valetudo - Connectivity Options - Auth Settings");
        await capture("auth");
        await press("[aria-label=back]");
        await until("document.title==='Valetudo - Connectivity Options'");
        if(rust)await until("document.querySelector('.heading')?.innerText.includes('Connectivity')");
        assert.deepEqual(errors,[]);
        console.log(name,dimensions,"SSE, API, drawer and back passed");
        return {dimensions,menu,writes,states,backTitle:await evaluate("document.title")};
    });
}

for(const mobile of [false,true]){
    const reference=await simulator((process.env.VALETUDO_ORIGINAL ?? "../..")+"/frontend/build",url=>exercise(url,false,mobile));
    const actual=await simulator("target/assets",url=>exercise(url,true,mobile));
    assert.deepEqual(actual,reference);
    const profile=(webkit?"webkit":"chrome")+(mobile?"-mobile":"-desktop");
    await writeFile("target/"+profile+".json",JSON.stringify({original:reference,rust:actual}));
}

// Keep the Back-button difference visible, separate from matching route titles.
async function redirectHistory(url){
    return browser(async({call,until,evaluate})=>{
        await call("Emulation.setDeviceMetricsOverride",{width:1200,height:864,mobile:false,deviceScaleFactor:1});
        await call("Page.navigate",{url:url+"/#/options/connectivity"});
        await until('document.title.includes("Connectivity") && document.querySelector(\'a[href="#/options/connectivity/auth"]\')');
        await until('[...document.querySelectorAll("button")].some(b=>b.textContent==="Hide")');
        await evaluate('[...document.querySelectorAll("button")].find(b=>b.textContent==="Hide").click()');
        await until('!document.querySelector(\'dialog[open],[role="dialog"]\')');
        const start=await evaluate("history.length");
        await evaluate('location.hash="#/unknown-route"');
        await until('location.hash==="#/" && document.title==="Valetudo"');
        const added=await evaluate("history.length")-start;
        await evaluate('window.backSeen=false; window.addEventListener("popstate",()=>{window.backSeen=true},{once:true}); history.back()');
        await until('window.backSeen && location.hash!=="#/unknown-route"');
        return {added,back:await evaluate("location.hash")};
    });
}
const original=await simulator((process.env.VALETUDO_ORIGINAL ?? "../..")+"/frontend/build",redirectHistory);
const rust=await simulator("target/assets",redirectHistory);
assert.deepEqual(original,{added:2,back:"#/"});
assert.deepEqual(rust,{added:1,back:"#/options/connectivity"});
console.log("Known invalid-route history difference",{original,rust});
await writeFile("target/"+(webkit?"webkit":"chrome")+"-history.json",JSON.stringify({original,rust}));
