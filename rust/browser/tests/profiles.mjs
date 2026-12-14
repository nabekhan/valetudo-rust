// Run both shipped frontends against the same model-specific HTTP fixtures.
// Forward static assets and unchanged simulator responses only to loopback.
import assert from "node:assert/strict";
import {setTimeout as sleep} from "node:timers/promises";
import {once} from "node:events";
import {readFile,writeFile} from "node:fs/promises";
import {createServer,request} from "node:http";
import {press} from "./press.mjs";
import {simulator} from "./loopback.mjs";
import {root} from "./original.mjs";

const [engine,viewport,implementation]=process.argv.slice(2);
assert.ok(["chrome","webkit"].includes(engine) && ["desktop","mobile"].includes(viewport));
const {browser}=await import("./"+engine+".mjs");
const mobile=viewport==="mobile";
const {catalog,models}=JSON.parse(await readFile("../robot/src/profiles.json"));
const {manufacturer,modelName,modelDetails,standalone}=models.find(m=>m.implementation===implementation);
const caps=standalone.map(i=>catalog[i]);
const basic="/api/v2/robot/capabilities/BasicControlCapability";
const attributes="/api/v2/robot/state/attributes";
const label="Café 🧹 <b>夜</b>";
const timer={enabled:false,id:"one",hour:6,minute:15,dow:[1,3,5],label,action:{type:"full_cleanup",params:{}}};

async function fixture(origin,rust) {
    const writes=[],reads=[];
    const attrs=await (await fetch(origin+attributes)).json();
    let connection,opens=0;
    const server=createServer(async(req,res)=>{
        const path=new URL(req.url,origin).pathname;
        const json=value=>{
            res.setHeader("Content-Type","application/json");
            res.end(JSON.stringify(value));
        };
        if(req.method!=="GET"){
            let body="";
            for await(const chunk of req)body+=chunk;
            writes.push([req.method,path,body]);
            res.end("OK");
            if(path===basic)connection?.end();
            return;
        }
        if(path.startsWith("/api/"))reads.push(path);
        if(path===attributes+"/sse"){
            connection=res;
            res.writeHead(200,{"Content-Type":"text/event-stream","Cache-Control":"no-cache"});
            res.write("retry: 250\n\n");
            if(++opens===2){
                attrs.find(a=>a.__class==="StatusStateAttribute").value="cleaning";
                res.write("event: StateAttributesUpdated\ndata: "+JSON.stringify(attrs)+"\n\n");
            }
            return;
        }
        if(path===attributes)return json(attrs);
        if(path==="/api/v2/robot")return json({implementation,manufacturer,modelName,modelDetails});
        if(path==="/api/v2/robot/capabilities")return json(caps.map(c=>c.name));
        if(path==="/api/v2/timers")return json({one:timer});
        for(const cap of caps){
            const base="/api/v2/robot/capabilities/"+cap.name;
            if(path===base+"/properties")return json(cap.properties);
            if(path===base+"/presets" && cap.presets)return json(cap.presets);
        }
        const upstream=request(origin+req.url,{headers:req.headers},reply=>{
            res.writeHead(reply.statusCode,reply.headers);
            reply.pipe(res);
        });
        upstream.on("error",()=>res.destroy());
        res.on("close",()=>upstream.destroy());
        upstream.end();
    });
    server.listen(0,"127.0.0.1");
    await once(server,"listening");
    try {
        const url="http://127.0.0.1:"+server.address().port;
        return await browser(async({call,until,evaluate,click,errors,events})=>{
            const width=mobile?390:1200,height=mobile?844:864;
            await call("Emulation.setDeviceMetricsOverride",{width,height,mobile,deviceScaleFactor:mobile?2:1});
            await call("Emulation.setTouchEmulationEnabled",{enabled:mobile});
            await call("Page.navigate",{url});
            const hide='[...document.querySelectorAll("button")].find(b=>b.textContent==="Hide")';
            await until(hide);
            await evaluate(hide+".click()");
            await until('!document.querySelector(\'dialog[open],[role="dialog"]\')');
            const toggle=rust?"#mobile":'main svg[width="200"]';
            if(mobile)await press({call,evaluate,until},mobile,toggle);
            const status=rust?"#status":".MuiTypography-overline";
            const group=rust?"#commands":".MuiButtonGroup-root";
            const controls=[];
            for(const expected of ["docked","cleaning"]){
                await until("document.querySelector('"+status+"')?.textContent.startsWith('"+expected+"')");
                const buttons="document.querySelectorAll('"+group+" button')";
                await until(buttons+"[0]?.getBoundingClientRect().width>0");
                const enabled=await evaluate("[..."+buttons+"].map(b=>!b.disabled)");
                assert.equal(enabled.length,4);
                controls.push([expected,enabled]);
                if(expected==="docked"){
                    // Controls can paint before the initial SSE handshake.
                    const deadline=Date.now()+6500;
                    while(!opens && Date.now()<deadline)await sleep(20);
                    assert.equal(opens,1);
                    await press({call,evaluate,until},mobile,group+" button:first-child");
                }
            }
            assert.ok(events.includes("StateAttributesUpdated"));
            if(mobile)await press({call,evaluate,until},mobile,toggle);
            await click('[aria-label="menu"]');
            await until('document.querySelectorAll(\'a[href^="#/"]\').length>5');
            const menu=await evaluate(`[...document.querySelectorAll('a[href^="#/"]')].map(a=>[a.hash,a.textContent.trim()])`);
            await click('a[href="#/valetudo/timers"]');
            await until("document.body.innerText.includes("+JSON.stringify(label)+")");
            await click('button[title="Add new timer"]');
            await until('document.body.innerText.includes("Add timer") && document.body.innerText.includes("Custom Label")');
            const title=await evaluate("document.title");
            assert.equal(await evaluate("location.hash"),"#/valetudo/timers");
            assert.deepEqual(errors,[]);
            const commands=writes.map(([method,path,body])=>[method,path,JSON.parse(body)]);
            assert.deepEqual(commands,[["PUT",basic,{action:"start"}]]);
            assert.equal(opens,2);
            const required=["/api/v2/robot/capabilities",attributes,"/api/v2/timers","/api/v2/timers/properties"];
            for(const path of required)assert.ok(reads.includes(path),path);
            return {controls,menu,title,label,commands,opens,reads:required.map(path=>[path,reads.filter(p=>p===path).length])};
        });
    } finally {
        server.close();
        server.closeAllConnections();
    }
}
const original=await simulator(root+"/frontend/build",url=>fixture(url,false));
const rust=await simulator("target/assets",url=>fixture(url,true));
assert.deepEqual(rust,original);
await writeFile("target/"+[engine,viewport,implementation].join("-")+".json",JSON.stringify({original,rust}));
console.log(engine,viewport,implementation,"controls, reconnect, timer label and editor matched");
