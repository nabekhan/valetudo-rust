// Use the already running, isolated MockValetudoRobot from simulator.mjs.
import assert from "node:assert/strict";
import {find,click,waitFor,route,fill} from "./environment.mjs";

export async function deviceSimulator(url){
    const read=async name=>{
        const reply=await fetch(url+"/api/v2/robot/capabilities/"+name+"Capability");
        assert.equal(reply.status,200);
        return reply.json();
    };
    const ready=()=>waitFor(()=>find(".device-panel")&&!find(".device-panel[disabled],.device-panel .skeleton"));
    const change=async(selector,value)=>{
        const item=find(selector);
        item.value=value;
        item.dispatchEvent(new window.Event("change",{bubbles:true}));
        await waitFor(()=>!item.isConnected);
        await ready();
    };
    await route("/options/robot");
    await ready();
    assert.equal(document.querySelectorAll("[data-toggle]").length,5);
    assert.equal(document.querySelectorAll("[data-choice]").length,2);
    await click("[data-toggle=KeyLock]");
    await ready();
    assert.deepEqual(await read("KeyLock"),{enabled:true});
    await change("[data-choice=CarpetSensorModeControl]","avoid");
    assert.deepEqual(await read("CarpetSensorModeControl"),{mode:"avoid"});
    await change("[data-choice=AutoEmptyDockAutoEmptyIntervalControl]","frequent");
    assert.deepEqual(await read("AutoEmptyDockAutoEmptyIntervalControl"),{interval:"frequent"});
    await click("#page a[href='#/options/robot/system']");
    await ready();
    await change("#volume","0");
    assert.deepEqual(await read("SpeakerVolumeControl"),{volume:0});
    await click("[data-action=device-sound]");
    fill("dnd-end","05:30");
    await click("#dnd-apply");
    await ready();
    const now=new Date();
    now.setHours(5,30,0,0);
    assert.deepEqual((await read("DoNotDisturb")).end,{hour:now.getUTCHours(),minute:now.getUTCMinutes()});
    // The simulator only advances operation timers. It never downloads files.
    fill("voice-url",url+"/synthetic.tar.gz");
    fill("voice-language","VA");
    await click("[data-action=device-voice]");
    await waitFor(()=>find("#device-VoicePackManagement").textContent.includes("Downloading"));
    await waitFor(()=>find("#device-VoicePackManagement").textContent.includes("Installing"),8500);
    await waitFor(()=>find("#device-VoicePackManagement").textContent.includes("Current language: VA"),9500);
    assert.equal((await read("VoicePackManagement")).operationStatus.type,"idle");
    await route("/robot/total_statistics");
    await ready();
    assert.equal(document.querySelectorAll(".total").length,3);
    assert.equal(find(".total strong").textContent,"02h 00m 00s");
    await route("/robot/consumables");
    await ready();
    assert.equal(document.querySelectorAll("#page [data-part]").length,5);
    const row=find("[data-part='mop/main']").closest(".row");
    assert.ok(row.textContent.includes("0d 00h 01m"));
    assert.equal(row.querySelector("progress").getAttribute("value"),"1");
    await click("[data-part='mop/main']");
    await click("[data-action=device-reset-confirm]");
    await waitFor(()=>!row.isConnected);
    assert.equal((await read("ConsumableMonitoring")).find(c=>c.type==="mop").remaining.value,1);
    console.log("Simulator device controls, speaker, DND, timed voice operation, totals and consumable reset passed");
}
