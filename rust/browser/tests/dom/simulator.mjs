import {deviceSimulator} from "./device-simulator.mjs";
import {setTimeout as sleep} from "node:timers/promises";
import {spawn} from "node:child_process";
import {resolve} from "node:path";
import {mkdtemp, readFile, rm, writeFile} from "node:fs/promises";
import {pathToFileURL} from "node:url";
import {once} from "node:events";
import {createInterface} from "node:readline";
import assert from "node:assert/strict";
import {mount,find,click,waitFor,route,fill} from "./environment.mjs";
import {installCanvas} from "./canvas.mjs";
const packaged=process.argv.includes("--package");
const tmp=await mkdtemp(resolve("target/simulator-"));
const env={PORT:"0",TMPDIR:tmp,PATH:""};
if(!packaged)env.VALETUDO_ASSETS=resolve("target/assets");
const binary=packaged?"../app/target/dist/valetudo":process.env.VALETUDO_TEST_APP??"../app/target/debug/valetudo";
const sim=spawn(resolve(binary),[],{env,cwd:tmp,stdio:["ignore","ignore","pipe"]});
try{
    const [line]=await Promise.race([once(createInterface({input:sim.stderr}),"line"),once(sim,"exit")]);
    const url=String(line).match(/http:\/\/127\.0\.0\.1:\d+/)?.[0];
    assert.ok(url,line);
    // Node reads the local Wasm file through a fetch adapter. Execute the exact pair
    // returned by the server, after comparing them to our local build.
    for(const [file,type] of [["valetudo.js","text/javascript"],["valetudo_bg.wasm","application/wasm"]]){
        const response=await fetch(url+"/"+file,{redirect:"error"});
        assert.equal(response.status,200);
        assert.equal(response.headers.get("content-type").split(";")[0],type);
        const bytes=Buffer.from(await response.arrayBuffer());
        assert.deepEqual(bytes,await readFile(resolve("target/assets",file)));
        if(file.endsWith(".wasm"))assert.ok(WebAssembly.validate(bytes));
        await writeFile(resolve(tmp,file),bytes);
    }
    await mount(url+"/",undefined,w=>installCanvas(w,{width:800,height:600,dpr:1,left:0,top:64}),
        pathToFileURL(resolve(tmp,"valetudo.js")));
    await waitFor(()=>find("#status"));
    await waitFor(()=>find("#map").width!==300 || find("#map-error").textContent.length>0);
    await waitFor(()=>!find("#map-error").textContent);
    const map=find("#map");
    assert.equal(map.width,800);
    assert.equal(map.height,600);
    await waitFor(()=>map.getContext("2d").getImageData(0,0,map.width,map.height).data.some((v,i)=>i%4===3 && v>0));
    console.log("Simulator",document.title,find("#stats").textContent,find("#map").width,find("#map-error").textContent);
    if(find("#welcome").open)await click("[data-action=hide]");
    await waitFor(()=>find("#fan_speed")&&find("#water_grade")&&find("#operation_mode"));
    for(const [id,name] of [["fan_speed","Turbo"],["water_grade","Low"],["operation_mode","Vacuum & Mop"]]){
        await click("#"+id+"-card .card-toggle");
        await click("#"+id+"-body [title='"+name+"']");
        await waitFor(()=>find("#"+id+"-label").textContent===name);
    }
    assert.equal(find("#attachments").childElementCount,3);
    assert.ok(find("[data-cap=MopDockCleanManualTrigger]").disabled);
    for(const [action,state] of [["start","cleaning"],["pause","paused"],["stop","idle"],["home","returning"]]){
        await click('[data-action="'+action+'"]');
        await waitFor(()=>find("#status").textContent===state);
    }
    // The mock advertises zones and go-to, and has a floor without room layers.
    const choose=async mode=>{
        await click('[data-action=edit-modes]');
        await click('[data-mode="'+mode+'"]');
    };
    await choose("zones");
    await click('[data-action=edit-zone]');
    assert.ok(find('[data-action=edit-zone]').disabled);
    await click('[data-action=edit-run]');
    await waitFor(()=>!find('[data-action=edit-clear]'));
    await choose("goto");
    for(const name of ["mousedown","mouseup"]){
        map.dispatchEvent(new window.MouseEvent(name,{button:0,clientX:411,clientY:397,cancelable:true}));
    }
    await click('[data-action=edit-run]');
    await waitFor(()=>!find('[data-action=edit-clear]'));
    await sleep(2150);
    const moved=await (await fetch(url+"/api/v2/robot/state/map")).json();
    const robot=moved.entities.find(e=>e.type==="robot_position");
    assert.deepEqual(robot.points,[2560,2681]);
    assert.deepEqual(moved.entities.find(e=>e.type==="path").points.slice(-2),robot.points);
    console.log("Simulator accepted zone cleaning and navigated to",robot.points);
    const angle=async()=>{
        const response=await fetch(url+"/api/v2/robot/state/map");
        return (await response.json()).entities.find(e=>e.type==="robot_position").metaData.angle;
    };
    const initial=await angle();
    await route("/robot/manual_control");
    await waitFor(()=>find("#manual")&&!find("#manual").hidden);
    await click("#manual-toggle");
    await waitFor(()=>find("#manual-toggle").checked);
    await click("#mode-keyboard");
    window.dispatchEvent(new window.KeyboardEvent("keydown",{key:"ArrowRight"}));
    await sleep(60);
    window.dispatchEvent(new window.KeyboardEvent("keyup",{key:"ArrowRight"}));
    for(let i=0;i<15 && await angle()===initial;i++)await sleep(80);
    assert.equal(await angle(),initial+30);
    await click("#manual-toggle");
    await waitFor(()=>!find("#manual-toggle").checked);
    console.log("Simulator presets, start, pause, stop, docking and manual rotation passed");
    await deviceSimulator(url);
    await click("[data-action=menu]");
    assert.ok(find("#drawer").open);
    await click("#nav a[href='#/options/connectivity']");
    await click("a[href='#/options/connectivity/auth']");
    await waitFor(()=>find("#enabled"));
    assert.equal(document.title,"Valetudo - Connectivity Options - Auth Settings");
    await click("[aria-label=back]");
    await waitFor(()=>find(".heading")?.textContent.includes("Connectivity"));
    await route("/valetudo/log");
    await waitFor(()=>find("#log")?.textContent.includes("simulator"));
    await route("/options/connectivity/auth");
    await waitFor(()=>find("#username"));
    assert.equal(find("#password").value,"");
    await click("#enabled");
    fill("username","test-user");
    fill("password","loopback-only");
    await click("#save");
    const protectedResponse=await fetch(url+"/api/v2/robot");
    assert.equal(protectedResponse.status,401);
    assert.equal(protectedResponse.headers.get("www-authenticate"),"Basic");
    const headers={Authorization:"Basic "+Buffer.from("test-user:loopback-only").toString("base64")};
    const authorized=await fetch(url+"/api/v2/valetudo/config/interfaces/http/auth/basic",{headers});
    assert.equal(authorized.status,200);
    assert.deepEqual(await authorized.json(),{enabled:true,username:"test-user",password:""});
    console.log("Simulator Wasm, boot, status, drawer, auth editor, back, log, Basic challenge and redaction passed");
}catch(e){console.error(e);process.exitCode=1}
finally{
    if(sim.pid && sim.exitCode===null && !sim.signalCode){
        const done=once(sim,"exit");
        sim.kill();
        const [code]=await done;
        if(code!==0)process.exitCode=1;
    }
    await rm(tmp,{recursive:true,force:true});
    process.exit(process.exitCode??0)
}
