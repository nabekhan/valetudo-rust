// Exercise the production hash routers against separate embedded mock processes.
import assert from "node:assert/strict";
import {readFile,writeFile} from "node:fs/promises";
import {setTimeout as sleep} from "node:timers/promises";
import {simulator} from "../loopback.mjs";

const wifi="/api/v2/robot/capabilities/WifiConfigurationCapability";
const prefixes=["","/options","/options/robot","/options/connectivity","/options/map_management","/options/valetudo","/valetudo","/robot"];
const unavailable=["/robot/camera","/options/map_management/spectator","/options/map_management/segments","/options/map_management/virtual_restrictions","/options/map_management/annotations"];

async function until(condition){
    for(let i=0;i<200;i++){
        if(condition())return;
        await sleep(30);
    }
    throw Error("Timeout waiting for "+condition);
}

async function walk(openPage,origin,rust,paths,titles){
    const reads=[];
    let connected=true;
    const intercept=({request,window})=>{
        if(new URL(request.url).pathname!==wifi)return;
        assert.equal(request.method,"GET");
        const status=connected?{state:"connected",details:{ssid:"Lab",signal:-75,ips:["127.0.0.1"]}}:{state:"not_connected"};
        reads.push(status.state);
        return window.Response.json(status);
    };
    const {w,requests,sources,errors,close}=await openPage(origin,rust,intercept);
    const doc=w.document;
    const rows=[];
    try{
        await until(()=>doc.querySelector("canvas")&&sources.length===2);
        assert.ok(reads.length&&reads.every(s=>s==="connected"));
        const menu=()=>doc.querySelector('[aria-label="menu"]');
        await until(menu);
        menu().click();
        const toggle=()=>doc.querySelector(rust?"#dark":".MuiDrawer-root input");
        await until(toggle);
        toggle().click();
        await until(()=>w.localStorage.getItem("palette-mode")==='"dark"');
        connected=false;
        for(const path of paths){
            const before=reads.length;
            w.location.hash="#"+path;
            // Happy DOM dispatches hashchange but React's history listens to popstate.
            if(!rust)w.dispatchEvent(new w.PopStateEvent("popstate"));
            const expected=path==="/options/valetudo/unknown-route"?"/options/valetudo":
                path.endsWith("/unknown-route")||unavailable.includes(path)?"/":path;
            await until(()=>w.location.hash==="#"+expected);
            await sleep(350);
            assert.equal(w.location.hash,"#"+expected);
            assert.ok(doc.title.startsWith("Valetudo"));
            if(expected==="/")assert.equal(doc.title,"Valetudo");
            else await until(()=>doc.title.endsWith(" - "+titles.get(expected)));
            assert.ok(doc.querySelector("main"),path);
            if(path==="/options/connectivity/wifi"){
                await until(()=>reads.length>before);
                assert.equal(reads.at(-1),"not_connected");
                assert.equal(Boolean(doc.querySelector("#provision")),false);
                assert.ok(!doc.body.textContent.includes("Please join the robot"));
            }
            rows.push([path,w.location.hash,doc.title]);
        }
        assert.ok(requests.every(([method])=>method==="GET"));
        // Keep the two UIs' different read strategies independently visible.
        // The native bounded log request retries only an unsatisfied suffix.
        if(rust){
            const log="/api/v2/valetudo/log/content";
            assert.deepEqual(errors,[log+" 500"]);
            assert.deepEqual(requests.filter(r=>r[1]===log).map(r=>r[2]),[500,200]);
        }else{
            assert.deepEqual(errors,[
                "/api/v2/robot/capabilities/DuststreamingCapability/properties 404",
                "/api/v2/robot/capabilities/QuirksCapability 404"
            ]);
        }
        assert.deepEqual(reads,["connected","not_connected"]);
        return {rows,theme:w.localStorage.getItem("palette-mode"),transition:[reads[0],reads.at(-1)]};
    }finally{await close();}
}

export async function navigation(openPage,original,profile){
    const menu=await readFile(original+"/../src/components/ValetudoAppBar.tsx","utf8");
    const titles=new Map([...menu.matchAll(/route: "([^"]+)",\s*title: "([^"]+)"/g)].map(m=>[m[1],m[2]]));
    const paths=[...titles.keys()];
    assert.equal(new Set(paths).size,29);
    for(const prefix of prefixes)paths.push(prefix+"/unknown-route");
    const run=(assets,rust)=>simulator(assets,url=>walk(openPage,url,rust,paths,titles),{embeddedMock:true});
    const pair={original:await run(original,false),rust:await run("target/assets",true)};
    assert.deepEqual(pair.original,pair.rust);
    await writeFile("target/navigation-"+profile+".json",JSON.stringify(pair));
    console.log(profile,paths.length,"hash destinations and titles, theme and connected/disconnected bypass matched");
}

async function setup(openPage,origin,rust){
    const writes=[];
    let scans=0;
    const intercept=async({request,window})=>{
        const path=new URL(request.url).pathname;
        if(request.method==="PUT"){
            assert.equal(path,wifi);
            writes.push(await request.json());
            return new window.Response("OK");
        }
        assert.equal(request.method,"GET");
        if(path.replace(/\/$/,"")==="/api/v2/robot/capabilities")
            return window.Response.json(["WifiConfigurationCapability","WifiScanCapability"]);
        if(path===wifi)return window.Response.json({state:"not_connected"});
        if(path===wifi.replace("Configuration","Scan")){
            scans++;
            const list=Array.from({length:7},(_,i)=>({details:{ssid:"Fixture-"+i,signal:-40-5*i}}));
            return window.Response.json([{details:{ssid:"Fixture-0",signal:-90}},...list.reverse(),{details:{ssid:""}}]);
        }
    };
    const {w,errors,close}=await openPage(origin,rust,intercept);
    const doc=w.document;
    const buttons=()=>[...doc.querySelectorAll('button,[role="button"]')];
    const button=text=>buttons().find(b=>b.textContent.trim().startsWith(text));
    const networks=()=>buttons().map(b=>b.textContent.trim()).filter(s=>s.startsWith("Fixture-"));
    try{
        await until(()=>button("See more results"));
        const first=networks();
        assert.equal(first.length,5);
        button("See more results").click();
        await until(()=>networks().length===7);
        const expanded=networks();
        const count=scans;
        button("Press to scan").click();
        await until(()=>scans>count&&button("Press to scan"));
        button("Fixture-6").click();
        const ssid=doc.querySelector(rust?"#ssid":'input[type="text"]');
        await until(()=>ssid.value==="Fixture-6");
        const password=doc.querySelector('input[type="password"]');
        const apply=()=>button("Apply");
        assert.ok(apply().disabled);
        const fill=(field,value)=>{
            Object.getOwnPropertyDescriptor(w.HTMLInputElement.prototype,"value").set.call(field,value);
            field.dispatchEvent(new w.Event("input",{bubbles:true}));
        };
        fill(ssid,"Synthetic");
        fill(password,"fixture-only");
        await until(()=>!apply().disabled);
        const toggle=doc.querySelector('[aria-label="toggle password visibility"]');
        password.focus();
        const down=new w.MouseEvent("mousedown",{bubbles:true,cancelable:true});
        toggle.dispatchEvent(down);
        assert.ok(down.defaultPrevented);
        for(const type of ["text","password"]){
            toggle.click();
            await until(()=>password.type===type);
            assert.equal(doc.activeElement===password,true);
        }
        apply().click();
        await until(()=>doc.body.textContent.includes("Wi-Fi configuration is applying"));
        assert.deepEqual(writes,[{ssid:"Synthetic",credentials:{type:"wpa2_psk",typeSpecificSettings:{password:"fixture-only"}}}]);
        assert.deepEqual(errors,[]);
        return {first,expanded,scans,submitted:writes.length,success:true};
    }finally{await close();}
}

export async function provision(openPage,original,profile){
    const run=(assets,rust)=>simulator(assets,url=>setup(openPage,url,rust),{embeddedMock:true});
    const pair={original:await run(original,false),rust:await run("target/assets",true)};
    assert.deepEqual(pair.original,pair.rust);
    await writeFile("target/provision-"+profile+".json",JSON.stringify(pair));
    console.log(profile,"embedded scan, selection, Wi-Fi edit and simulated submission matched");
}

async function configureWifi(openPage,origin,rust){
    const writes=[];
    let reads=0,reloads=0;
    const intercept=async({request,window})=>{
        const path=new URL(request.url).pathname;
        if(request.method==="PUT"){
            assert.equal(path,wifi);
            writes.push(await request.json());
            return new window.Response("OK");
        }
        assert.equal(request.method,"GET");
        if(path==="/"&&writes.length){
            reloads++;
            return new window.Response("<!doctype html><title>Reload</title>",{headers:{"Content-Type":"text/html"}});
        }
        if(path===wifi+"/properties")return window.Response.json({provisionedReconfigurationSupported:true});
        if(path===wifi){
            reads++;
            return window.Response.json({state:"connected",details:{ssid:"Lab"+reads,signal:-65,ips:["127.0.0.1"]}});
        }
    };
    const {w,errors,close}=await openPage(origin,rust,intercept);
    const doc=w.document;
    const find=s=>doc.querySelector(s);
    const button=text=>[...doc.querySelectorAll("button")].find(b=>b.textContent.trim()===text);
    const menu=()=>find('[aria-label="menu"]');
    const visible=()=>!!find(rust?"#drawer[open]":".MuiDrawer-root");
    const anchors=()=>[...doc.querySelectorAll((rust?"#nav":".MuiDrawer-root")+' a[target="_blank"]')];
    async function show(){
        if(!visible())menu().click();
        await until(()=>visible()&&anchors().length===4);
        await sleep(260);
    }
    try{
        await until(()=>find("canvas")&&menu());
        await show();
        const links=anchors().map(a=>a.getAttribute("href"));
        assert.deepEqual(links,["./swagger/","https://valetudo.cloud","https://github.com/Hypfer/Valetudo","https://github.com/sponsors/Hypfer"]);
        for(const link of anchors()){
            // Exercise the listener only. No external navigation is permitted.
            link.addEventListener("click",e=>e.preventDefault(),{once:true});
            link.click();
            await sleep(280);
            assert.ok(visible());
        }
        const heads=[...doc.querySelectorAll(rust?"#nav h3":".MuiDrawer-root .MuiListSubheader-root")];
        assert.deepEqual(heads.map(h=>h.textContent),["Robot","Options","Misc","Links"]);
        for(const heading of heads){
            heading.click();
            await sleep(270);
            assert.ok(visible());
        }
        const dark=find(rust?"#dark":".MuiDrawer-root input[type=checkbox]");
        dark.click();
        await sleep(360);
        assert.ok(visible());
        // Keep the intentional keyboard-access difference separate from paired results.
        const press=key=>anchors()[0].dispatchEvent(new w.KeyboardEvent("keydown",{key,bubbles:true}));
        press("Tab");
        await sleep(450);
        const tabKeptOpen=visible();
        assert.equal(tabKeptOpen,rust);
        const dismissed=[];
        for(const gesture of ["x","Escape","panel"]){
            await show();
            if(gesture==="panel")find(rust?"#nav":".MuiDrawer-paper [role=presentation]").click();
            else press(gesture);
            await until(()=>!visible());
            dismissed.push(gesture);
        }
        await show();
        const backdrop=find(rust?"#drawer":".MuiDrawer-root .MuiBackdrop-root");
        backdrop.dispatchEvent(new w.MouseEvent("click",{bubbles:true,clientX:w.innerWidth-1,clientY:720}));
        await sleep(450);
        assert.ok(!visible());
        await show();
        find('a[href="#/options/connectivity"]').click();
        await until(()=>!visible()&&find('a[href="#/options/connectivity/wifi"]'));
        find('a[href="#/options/connectivity/wifi"]').click();
        await until(()=>find('input[type=password]')&&button("Save configuration"));
        const ssid=find(rust?"#ssid":"main input[type=text]");
        const password=find("main input[type=password]");
        const save=()=>button("Save configuration");
        assert.ok(save().disabled);
        const fill=(field,value)=>{
            Object.getOwnPropertyDescriptor(w.HTMLInputElement.prototype,"value").set.call(field,value);
            field.dispatchEvent(new w.Event("input",{bubbles:true}));
        };
        fill(ssid,"Guest");
        fill(password,"fixture-only");
        await until(()=>!save().disabled);
        await until(()=>doc.body.textContent.includes("Lab"+reads));
        const before=reads;
        const refresh=find(rust?"#refresh-status":'main [title="Refresh"]');
        await until(()=>!refresh.disabled);
        refresh.click();
        await until(()=>reads===before+1&&doc.body.textContent.includes("Lab"+reads));
        assert.equal(ssid.value,"Guest");
        assert.equal(password.value,"fixture-only");
        const eye=find('[aria-label="toggle password visibility"]');
        password.focus();
        const down=new w.MouseEvent("mousedown",{bubbles:true,cancelable:true});
        eye.dispatchEvent(down);
        assert.ok(down.defaultPrevented);
        for(const type of ["text","password"]){
            eye.click();
            await until(()=>password.type===type);
            assert.equal(doc.activeElement===password,true);
        }
        for(const choice of ["No","Yes"]){
            save().click();
            await until(()=>button(choice));
            button(choice).click();
            if(choice==="No"){
                await sleep(450);
                assert.equal(writes.length,0);
                assert.equal(ssid.value,"Guest");
                assert.equal(password.value,"fixture-only");
            }
        }
        await until(()=>button("OK"));
        assert.deepEqual(writes,[{ssid:"Guest",credentials:{type:"wpa2_psk",typeSpecificSettings:{password:"fixture-only"}}}]);
        assert.deepEqual(errors,[]);
        const groups=heads.map(h=>h.textContent);
        button("OK").click();
        await until(()=>reloads===1);
        assert.equal(writes.length,1);
        return {tabKeptOpen,matched:{links,groups,dismissed,reads,confirmed:writes.length,reloads}};
    }finally{await close();}
}


async function readonlyWifi(openPage,origin,rust){
    const intercept=async({request,window})=>{
        assert.equal(request.method,"GET");
        const path=new URL(request.url).pathname;
        if(path===wifi+"/properties")return window.Response.json({provisionedReconfigurationSupported:false});
        if(path===wifi)return window.Response.json({state:"connected",details:{ssid:"Lab",signal:-65,ips:["127.0.0.1"]}});
    };
    const {w,errors,close}=await openPage(origin,rust,intercept);
    try{
        const doc=w.document;
        await until(()=>doc.querySelector("canvas")&&doc.querySelector('[aria-label="menu"]'));
        w.location.hash="#/options/connectivity/wifi";
        if(!rust)w.dispatchEvent(new w.PopStateEvent("popstate"));
        await until(()=>doc.body.textContent.includes("factory-reset"));
        const link=doc.querySelector('main a[href="https://valetudo.cloud"]');
        assert.equal(link.target,"_blank");
        assert.ok(link.relList.contains("noreferrer"));
        assert.ok(!doc.querySelector('main input[type=password]'));
        assert.ok(!doc.body.textContent.includes("Save configuration"));
        assert.deepEqual(errors,[]);
        return {help:link.getAttribute("href"),editable:false};
    }finally{await close();}
}

export async function controls(openPage,original,profile,scenario){
    const exercise=scenario==="controls"?configureWifi:readonlyWifi;
    const run=(assets,rust)=>simulator(assets,url=>exercise(openPage,url,rust),{embeddedMock:true});
    const before=await run(original,false);
    const after=await run("target/assets",true);
    const pair=scenario==="controls"?{
        original:before.matched,rust:after.matched,
        tabKeptOpen:{original:before.tabKeptOpen,rust:after.tabKeptOpen}
    }:{original:before,rust:after};
    assert.deepEqual(pair.original,pair.rust);
    await writeFile("target/"+scenario+"-"+profile+".json",JSON.stringify(pair));
    console.log(profile,scenario,"Wi-Fi checks matched",pair.tabKeptOpen??"read only");
}
