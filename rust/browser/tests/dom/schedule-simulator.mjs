// Drive the generated release module against a fresh Rust MockValetudoRobot.
// Only the test child receives the disposable settings and loopback port.
import {spawn} from "node:child_process";
import {once} from "node:events";
import {setTimeout as sleep} from "node:timers/promises";
import {resolve} from "node:path";
import {createInterface} from "node:readline";
import assert from "node:assert/strict";
import {mount,find,click,waitFor,route,fill} from "./environment.mjs";

const sim=spawn(process.env.VALETUDO_TEST_APP??"../app/target/debug/valetudo",[],{
    env:{PORT:"0",VALETUDO_ASSETS:resolve("target/assets"),TMPDIR:resolve("target")},
    stdio:["ignore","ignore","pipe"]
});
const act=name=>click('[data-action="'+name+'"]');
function select(selector,value){
    const node=find(selector);
    assert.ok(node,selector);
    node.value=value;
    assert.equal(node.value,value);
    node.dispatchEvent(new window.Event("change",{bubbles:true}));
}

// Optional wall-time test. The original evaluator checks the preceding
// minute every 60 seconds, so the next local minute runs on its second tick.
async function scheduled(url,read){
    await act("timer-add");
    await waitFor(()=>find("#preset-fan_speed_control"));
    const due=new Date(Date.now()+60000);
    fill("timer-time",[due.getHours(),due.getMinutes()].map(n=>String(n).padStart(2,"0")).join(":"));
    if(!find("#timer-day-"+due.getDay()).checked)await click("#timer-day-"+due.getDay());
    for(const other of document.querySelectorAll("[data-day]")){
        if(other.checked&&Number(other.dataset.day)!==due.getDay())await click("#"+other.id);
    }
    select("#preset-fan_speed_control","turbo");
    await click("#enable-fan_speed_control");
    select("#timer-action","segment_cleanup");
    await click('[data-segment="foo_id"]');
    await act("timer-save");
    await waitFor(()=>find(".timer-card"));
    const [saved]=Object.values(await read("timers"));
    assert.deepEqual([saved.hour,saved.minute,saved.dow],[due.getUTCHours(),due.getUTCMinutes(),[due.getUTCDay()]]);
    assert.equal(saved.enabled,true);
    assert.deepEqual(saved.action,{type:"segment_cleanup",params:{segment_ids:["foo_id"]}});
    const state=async()=>{
        const attrs=await read("robot/state/attributes");
        return [attrs.find(a=>a.type==="fan_speed").value,attrs.find(a=>a.__class==="StatusStateAttribute").value];
    };
    const initial=await state();
    assert.notEqual(initial[0],"turbo");
    assert.notEqual(initial[1],"cleaning");
    const events=await read("events");
    const event=events.find(e=>e.__class==="DustBinFullValetudoEvent");
    await act("events");
    const selector='[data-id="'+event.id+'"]';
    assert.equal(find(selector).disabled,false);
    const response=await fetch(url+"/api/v2/events/"+event.id+"/interact",{
        method:"PUT",headers:{"Content-Type":"application/json"},body:JSON.stringify({interaction:"ok"})
    });
    assert.equal(response.status,200);
    await waitFor(()=>find(selector).disabled,35000);
    assert.equal(find("#badge").textContent,String(events.filter(e=>!e.processed).length-1));
    console.log("Event polling detected another local client's interaction");
    await act("events-close");
    const start=Date.now();
    let snapshot=await state();
    while(snapshot[0]!=="turbo"&&Date.now()-start<105000){
        await sleep(1000);
        snapshot=await state();
    }
    assert.deepEqual(snapshot,["turbo",initial[1]]);
    await sleep(5500);
    assert.deepEqual(await state(),["turbo","cleaning"]);
    await act("timer-delete");
    await act("timer-delete-confirm");
    await waitFor(()=>find("#timer-cards p"));
    assert.deepEqual(await read("timers"),{});
    console.log("Scheduled segment cleanup passed two real minute evaluations and the preset delay");
}

try {
    const [line]=await once(createInterface({input:sim.stderr}),"line");
    const url=line.match(/http:\/\/127\.0\.0\.1:\d+/)?.[0];
    assert.ok(url,line);
    const read=async path=>{
        const response=await fetch(url+"/api/v2/"+path);
        assert.equal(response.status,200,path);
        return response.json();
    };
    await mount(url+"/#/valetudo/timers");
    await waitFor(()=>find("#timer-cards p"));
    if(find("#welcome").open)await act("dismiss");
    await waitFor(()=>!find("#welcome").open);
    assert.deepEqual(await read("timers"),{});
    if(process.argv[2]==="scheduled"){
        await scheduled(url,read);
    }else{
        await act("timer-add");
        await waitFor(()=>find("#preset-operation_mode_control"));
        assert.equal(find("#timer-time").value,"06:00");
        await click("#timer-enabled");
        fill("timer-label","Mock weekly");
        fill("timer-time","23:58");
        await click("#timer-day-0");
        for(const [kind,value] of [["water_usage","medium"],["operation_mode","vacuum_and_mop"],["fan_speed","high"]]){
            await click("#enable-"+kind+"_control");
            select("#preset-"+kind+"_control",value);
        }
        select("#timer-action","segment_cleanup");
        await waitFor(()=>find("#timer-order"));
        assert.equal(find("#timer-save").disabled,true);
        await click('[data-segment="bar_id"]');
        await click('[data-segment="foo_id"]');
        await click("#timer-order");
        select("#timer-iterations","2");
        await act("timer-save");
        await waitFor(()=>find(".timer-card"));
        const [timer]=Object.values(await read("timers"));
        assert.equal(timer.label,"Mock weekly");
        assert.equal(timer.enabled,false);
        assert.equal(timer.dow.length,6);
        assert.deepEqual(timer.action,{type:"segment_cleanup",params:{segment_ids:["bar_id","foo_id"],iterations:2,custom_order:true}});
        assert.deepEqual(timer.pre_actions.map(a=>a.params.value),["medium","vacuum_and_mop","high"]);
        assert.equal(find(".timer-card time").textContent,"23:58");
        await route("/valetudo/about");
        await route("/valetudo/timers");
        await act("timer-edit");
        await waitFor(()=>find("#timer-order")&&find("#enable-fan_speed_control"));
        assert.ok(find("#timer-order").checked);
        assert.equal(find("#timer-iterations").value,"2");
        assert.equal(find("#preset-fan_speed_control").value,"high");
        await click("#enable-operation_mode_control");
        await click("#enable-water_usage_control");
        select("#timer-action","full_cleanup");
        fill("timer-label","Mock full");
        await act("timer-save");
        await waitFor(()=>find(".timer-card")?.textContent.includes("Mock full"));
        const updated=await read("timers/"+timer.id);
        assert.equal(updated.enabled,false);
        assert.deepEqual(updated.action,{type:"full_cleanup",params:{}});
        assert.deepEqual(updated.pre_actions,[{type:"fan_speed_control",params:{value:"high"}}]);
        const old=find(".timer-card");
        await act("timer-execute");
        await act("timer-execute-confirm");
        await waitFor(()=>!old.isConnected,12000);
        const attributes=await read("robot/state/attributes");
        assert.equal(attributes.find(a=>a.type==="fan_speed").value,"high");
        assert.equal(attributes.find(a=>a.__class==="StatusStateAttribute").value,"cleaning");
        await act("timer-delete");
        await act("timer-delete-confirm");
        await waitFor(()=>find("#timer-cards p"));
        assert.deepEqual(await read("timers"),{});

        const events=await read("events");
        await act("events");
        assert.equal(find("#badge").textContent,String(events.filter(e=>!e.processed).length));
        const error=events.find(e=>e.__class==="ErrorStateValetudoEvent");
        await click('[data-id="'+error.id+'"]');
        await waitFor(()=>find('[data-id="'+error.id+'"]').disabled);
        assert.equal((await read("events")).find(e=>e.id===error.id).processed,true);
        await click('[data-id=pending_map_change][data-response=no]');
        await waitFor(()=>find('[data-id=pending_map_change]').disabled);
        assert.equal((await read("events")).find(e=>e.id==="pending_map_change").processed,true);
        assert.equal(find("#events .alerts").textContent,"");
        await act("events-close");
        await route("/robot/consumables");
        await click('[data-part="mop/main"]');
        assert.match(find("#modal").textContent,/Reset consumable/);
        const oldRow=find('[data-part="mop/main"]');
        await act("device-reset-confirm");
        await waitFor(()=>!oldRow.isConnected&&!find('[data-part="mop/main"]').disabled);
        const parts=await read("robot/capabilities/ConsumableMonitoringCapability");
        assert.equal(parts.find(p=>p.type==="mop").remaining.value,1);
        assert.equal(find("#snacks").textContent,"");
        console.log("Live Rust simulator passed timer CRUD, presets, ordered segments, execute-now with observed fan and cleaning state, two event responses and mop reset");
    }
} catch(error) {
    console.error(error,globalThis.document&&[find("#snacks")?.textContent,find("dialog[open] .alerts")?.textContent]);
    process.exitCode=1;
} finally {
    if(sim.exitCode===null){const done=once(sim,"exit");sim.kill();await done}
    process.exit(process.exitCode??0);
}
