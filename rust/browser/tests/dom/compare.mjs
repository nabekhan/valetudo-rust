// Both release builds run on their own untouched simulator. Happy DOM does
// not lay out elements, so supply matching CSS canvas boxes to Skia.
import assert from "node:assert/strict";
import {createHash} from "node:crypto";
import {readFile,writeFile} from "node:fs/promises";
import {resolve} from "node:path";
import {pathToFileURL} from "node:url";
import {setTimeout as sleep} from "node:timers/promises";
import {GlobalFonts,DOMPoint,Path2D} from "@napi-rs/canvas";
import {Browser} from "happy-dom";
import {EventSource} from "eventsource";
import Worker from "./worker.mjs";
import {simulator} from "../loopback.mjs";
import {installCanvas} from "./canvas.mjs";
import {loadWasm} from "./environment.mjs";

const original=(process.env.VALETUDO_ORIGINAL ?? "../..")+"/frontend/build";
const profile=process.argv[2];
assert.ok(["mobile","desktop"].includes(profile),"Choose mobile or desktop");
const mobile=profile==="mobile";
const viewport=mobile?{width:390,height:844}:{width:1200,height:864};
const box=mobile?{width:390,height:720,top:56,dpr:2,left:0}:{width:799,height:800,top:64,dpr:1,left:0};
const attributes="/api/v2/robot/state/attributes";
const map="/api/v2/robot/state/map";
const capabilities="/api/v2/robot/capabilities/";

async function loadFont(face){
    const family=face.includes("IBM")?"ibm-plex-sans":"jetbrains-mono";
    const data=await readFile("target/assets/files/"+family+"-latin-"+parseInt(face)+"-normal.woff");
    const font=GlobalFonts.register(data);
    assert.ok(font,face);
    return [font];
}

async function openPage(origin,rust,intercept){
    const requests=[],events=[],sources=[],errors=[],workers=[];
    const trace=[],traceStart=performance.now();
    const local=path=>{
        const url=new URL(path,origin);
        assert.equal(url.origin,origin);
        return url.pathname;
    };
    class Source extends EventSource {
        constructor(path,options){
            const endpoint=local(path);
            assert.ok([map+"/sse",attributes+"/sse"].includes(endpoint) || (process.argv[3]==="navigation" && intercept && endpoint==="/api/v2/valetudo/log/content/sse"));
            assert.equal(options.withCredentials,true);
            super(new URL(path,origin),options);
            sources.push(this);
            for(const type of ["MapUpdated","StateAttributesUpdated"]){
                this.addEventListener(type,e=>{
                    const data=JSON.parse(e.data);
                    trace.push([Math.round(performance.now()-traceStart),type,
                        type==="StateAttributesUpdated"?data.find(a=>a.__class==="BatteryStateAttribute")?.level:null]);
                    events.push([type,type==="MapUpdated"?data.entities:data]);
                });
            }
            this.addEventListener("error",e=>errors.push(e.message??endpoint));
        }
    }
    class BundleWorker extends Worker {
        constructor(path,options){
            const name=local(path);
            if(rust){
                assert.equal(name,"/valetudo.js");
                super(resolve("target/assets/valetudo.js"),options);
            }else{
                assert.match(name,/^\/static\/js\/[\w.]+\.js$/);
                // MessagePort provides the real MessageEvent.origin used by
                // the original worker. web-worker's Event omits that field.
                const file=pathToFileURL(resolve(original,"."+name));
                const source='import {parentPort} from "node:worker_threads";globalThis.self=parentPort;parentPort.start();await import('+JSON.stringify(file.href)+');';
                super("data:text/javascript,"+encodeURIComponent(source),{type:"module"});
            }
            this.addEventListener("error",e=>errors.push(String(e)));
            workers.push(this);
        }
    }
    const browser=new Browser({settings:{
        viewport,
        navigator:mobile?{userAgent:"Mozilla/5.0 (Linux; Android) AppleWebKit/537.36 Mobile",maxTouchPoints:5}:{},
        enableJavaScriptEvaluation:!rust,
        disableJavaScriptFileLoading:rust,
        disableIframePageLoading:true,
        navigation:{beforeContentCallback(w){
            w.addEventListener("error",e=>errors.push(e.message));
            w.document.fonts={load:loadFont};
            if(!rust){
                installCanvas(w,box);
                Object.assign(w,{DOMPoint,Path2D,Image:globalThis.Image,ImageData:globalThis.ImageData,
                    DOMMatrix:globalThis.DOMMatrix,EventSource:Source,Worker:BundleWorker});
            }
        }},
        fetch:{interceptor:{
            async beforeAsyncRequest(args){local(args.request.url);return intercept?.(args)},
            async afterAsyncResponse({request,response}){
                const path=local(request.url);
                if(path.startsWith("/api/"))requests.push([request.method,path,response.status]);
                if(!response.ok)errors.push(path+" "+response.status);
            }
        }}
    }});
    const page=browser.newPage();
    await page.goto(origin+"/");
    const w=page.mainFrame.window;
    if(rust){
        // Node reads Wasm from disk. Verify both files against
        // the HTTP responses before loading the release modules from disk.
        const startup=page.virtualConsolePrinter.readAsString();
        assert.match(startup,/^NotSupportedError: Failed to load module "\.\/valetudo.js". JavaScript file loading is disabled\./);
        for(const name of ["valetudo.js","valetudo_bg.wasm"]){
            const response=await fetch(origin+"/"+name);
            assert.equal(response.status,200);
            assert.ok(Buffer.from(await response.arrayBuffer()).equals(await readFile("target/assets/"+name)));
        }
        await loadWasm(page,undefined,()=>{
            installCanvas(w,box);
            Object.assign(globalThis,{EventSource:Source,Worker:BundleWorker});
        });
    }
    async function close(){
        for(const source of sources)source.close();
        for(const worker of workers)worker.terminate();
        await browser.close();
    }
    return {w,page,requests,events,trace,sources,errors,workers,close};
}

async function exercise(origin,rust){
    const {w,page,requests,events,trace,sources,errors,workers,close}=await openPage(origin,rust);
    const digest=bytes=>createHash("sha256").update(bytes).digest("hex");
    const doc=w.document;
    const find=s=>doc.querySelector(s);
    const all=s=>[...doc.querySelectorAll(s)];
    const buttons=()=>all(rust?"#commands button":".MuiButtonGroup-root button");
    const state=()=>find(rust?"#status":".MuiTypography-overline")?.textContent.split(" ")[0];
    const frame=()=>{
        const canvas=find("canvas");
        if(!canvas||canvas.width!==box.width*box.dpr||canvas.height!==box.height*box.dpr)return;
        return Buffer.from(canvas.getContext("2d").getImageData(0,0,canvas.width,canvas.height).data.buffer);
    };
    const until=async check=>{
        const start=Date.now();
        while(!check()){
            if(errors.length||Date.now()-start>6500)throw Error("Waiting for "+check+"\n"+errors.join("\n")+"\n"+doc.body.innerText.slice(0,650)+"\n"+page.virtualConsolePrinter.readAsString().slice(-900));
            await sleep(30);
        }
    };
    const put=async(cap,body)=>{
        const response=await fetch(origin+capabilities+cap+"Capability",{
            method:"PUT",headers:{"Content-Type":"application/json"},body:JSON.stringify(body)
        });
        assert.equal(response.status,200,await response.text());
    };
    try{
        const hide=()=>all("button").find(b=>b.textContent==="Hide");
        await until(()=>hide()&&state()==="docked"&&sources.length===2&&sources.every(s=>s.readyState===1));
        await until(()=>find('[aria-label="Events"]')?.textContent==="4");
        const welcome=find(rust?"#welcome":'[role="dialog"]').textContent.replace(/\s/g,"");
        hide().click();
        await until(()=>!find(rust?"#welcome[open]":'[role="dialog"]'));
        await until(()=>frame()?.some(v=>v));
        const initial=frame();
        const view={welcome,title:doc.title,badge:find('[aria-label="Events"]').textContent,dimensions:[find("canvas").width,find("canvas").height]};
        const toggle=()=>rust?find("#mobile"):find('main svg[width="200"]')?.parentElement;
        const visible=element=>{
            for(let e=element;e;e=e.parentElement){
                if(w.getComputedStyle(e).display==="none")return false;
            }
            return !!element;
        };
        assert.equal(visible(toggle()),mobile);
        assert.equal(visible(buttons()[0]),!mobile);
        const reads=()=>requests.filter(r=>r[1]===attributes).length;
        const initialReads=mobile?2:1;
        if(mobile){
            // Opening the original sheet remounts its queries. Wait past
            // the one-second attributes stale time to make this deterministic.
            await sleep(1100);
            toggle().click();
            await until(()=>reads()===initialReads);
            await until(()=>!visible(find("canvas"))&&visible(buttons()[0]));
        }
        await until(()=>doc.body.innerText.includes("Current Statistics")&&doc.body.innerText.includes("063.00 m²"));
        const stats=doc.body.innerText.split("Robot").at(-1).replace(/\s/g,"");
        const homeRequests=requests.map(r=>r.join(" ")).sort();
        const controls=[];
        const record=async status=>{
            await until(()=>state()===status&&buttons().length===4&&buttons().some(b=>!b.disabled));
            controls.push([status,buttons().map(b=>!b.disabled)]);
        };
        await record("docked");
        buttons()[0].click();
        await record("cleaning");
        await until(()=>reads()===initialReads+1);
        // A separate client's command must reach the UI through SSE alone.
        await put("BasicControl",{action:"pause"});
        await record("paused");
        assert.equal(reads(),initialReads+1);
        buttons()[2].click();
        await record("idle");
        if(mobile){
            toggle().click();
            await until(()=>visible(find("canvas"))&&!visible(buttons()[0]));
        }
        // The mock publishes a battery update every five seconds. Wait
        // for that SSE and then move, so the attributes cache will be
        // stale by the time the simulator finishes its two-second trip.
        await until(()=>doc.body.textContent.includes("Battery: 99%"));
        const target=[2560,2681];
        await put("GoToLocation",{action:"goto",coordinates:{x:target[0],y:target[1]}});
        await until(()=>events.some(([type,data])=>type==="MapUpdated"&&data.some(e=>e.type==="robot_position"&&e.points.join()===target.join())));
        await sleep(250);
        assert.ok(frame().equals(initial),"same nonce must preserve current frame");
        assert.equal(requests.filter(r=>r[1]===map).length,1);
        const movement=events.filter(([type])=>type==="MapUpdated").map(([,entities])=>entities);
        assert.deepEqual(movement.at(-1).find(e=>e.type==="path").points.slice(-2),target);
        const states=events.filter(([type])=>type==="StateAttributesUpdated")
            .map(([,data])=>data.find(a=>a.__class==="StatusStateAttribute").value);
        assert.deepEqual(states,["cleaning","paused","idle","idle"],
            JSON.stringify({rust,states,trace}));
        find('[aria-label="menu"]').click();
        const links=()=>all('a[href^="#/"]');
        await until(()=>links().length>5);
        const menu=links().map(e=>[e.hash,e.textContent.trim()]);
        const dark=find(rust?"#dark":".MuiDrawer-root input");
        dark.click();
        await until(()=>w.localStorage.getItem("palette-mode")==='"dark"');
        await until(()=>frame()?.equals(initial)===false);
        await until(()=>reads()===initialReads+2+Number(mobile));
        await sleep(250);
        const updated=frame();
        find('a[href="#/options/connectivity"]').click();
        await until(()=>find('a[href="#/options/connectivity/auth"]'));
        const connectivity=doc.title;
        const settings=all('a[href^="#/options/connectivity/"]').map(a=>[a.hash,a.textContent.replace(/\s/g,"")]);
        find('a[href="#/options/connectivity/auth"]').click();
        await until(()=>doc.title.endsWith("Auth Settings")&&find('input[type="password"]'));
        const auth=doc.title;
        const password=find('main input[type="password"]');
        const checkbox=find('main input[type="checkbox"]');
        const eye=find('[aria-label="toggle password visibility"]');
        const save=()=>all("main button").find(e=>e.textContent==="Save configuration");
        assert.ok(password.disabled&&save().disabled);
        const authStates=[password.disabled,save().disabled];
        checkbox.click();
        await until(()=>!password.disabled&&!save().disabled);
        authStates.push(password.disabled,save().disabled);
        password.focus();
        const down=new w.MouseEvent("mousedown",{bubbles:true,cancelable:true});
        eye.dispatchEvent(down);
        assert.ok(down.defaultPrevented,"Toggling visibility must not steal password focus");
        for(const type of ["text","password"]){
            eye.click();
            await until(()=>password.type===type);
            assert.equal(doc.activeElement===password,true);
            authStates.push([password.type,doc.activeElement===password,down.defaultPrevented]);
        }
        find('[aria-label="back"]').click();
        await until(()=>doc.title===connectivity);
        // Both subscriptions have a 500ms grace period on route changes.
        // Check that each application closes its own connections.
        await until(()=>sources.every(s=>s.readyState===EventSource.CLOSED));
        const log=page.virtualConsolePrinter.readAsString();
        assert.doesNotMatch(log,/Error:|unexpected origin/);
        assert.deepEqual(errors,[]);
        assert.equal(workers.length,1);
        assert.equal(movement.length,2);
        assert.equal(menu.length,15);
        assert.equal(settings.length,5);
        assert.equal(view.badge,"4");
        assert.equal(sources.length,2);
        return {view,initial:digest(initial),updated:digest(updated),stats,controls,states,movement,menu,
            homeRequests,requests:requests.map(r=>r.join(" ")).sort(),connectivity,settings,auth,authStates};
    }finally{
        await close();
    }
}

try{
    if(["controls","readonlyWifi"].includes(process.argv[3])){
        const {controls}=await import("./navigation.mjs");
        await controls(openPage,original,profile,process.argv[3]);
    } else if(process.argv[3]==="provision"){
        const {provision}=await import("./navigation.mjs");
        await provision(openPage,original,profile);
    } else if(process.argv[3]==="navigation"){
        const {navigation}=await import("./navigation.mjs");
        await navigation(openPage,original,profile);
    } else {
        const reference=await simulator(original,url=>exercise(url,false));
        const actual=await simulator("target/assets",url=>exercise(url,true));
        assert.deepEqual(actual,reference);
        const summarize=({view,initial,updated,controls,states,movement,menu,requests,settings,auth,authStates})=>({
            dimensions:view.dimensions,light:initial,dark:updated,controls,states,mapEvents:movement.length,
            menu,requests,settings,auth,authStates
        });
        await writeFile("target/dom-"+profile+".json",JSON.stringify({
            original:summarize(reference),rust:summarize(actual)
        }));
        console.log(profile,actual.view.dimensions,"light and dark RGBA",actual.initial,actual.updated);
        console.log(actual.menu.length,"routes,",actual.requests.length,"API responses,",actual.states,
            actual.movement.length,"map events, controls, settings and back navigation matched");
    }
} catch(e){console.error(e);process.exitCode=1}
finally{process.exit(process.exitCode??0)}
