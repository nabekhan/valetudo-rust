// Use the production HTTP client, named SSE listeners and canvas against a live Rust session.
import assert from "node:assert/strict";
import {readFile} from "node:fs/promises";
import {gzipSync} from "node:zlib";
import {createHash, createCipheriv} from "node:crypto";
import {createSocket} from "node:dgram";
import {mount, find, click, waitFor, route} from "./environment.mjs";
import {installCanvas} from "./canvas.mjs";

const [port, upload, cloud] = process.argv.slice(2).map(Number);
for (const n of [port,upload,cloud]) assert.ok(Number.isInteger(n) && n>0 && n<=65535);
const base = "http://127.0.0.1:"+port;
const action = name => click('[data-action="'+name+'"]');

function push() {
    const hash = (...parts) => createHash("md5").update(Buffer.concat(parts)).digest();
    const token = Buffer.alloc(16,0x29);
    const key = hash(token);
    const cipher = createCipheriv("aes-128-cbc", key, hash(key,token));
    const message = {id:101,method:"props",params:{battery:73,state:5}};
    const data = Buffer.concat([cipher.update(JSON.stringify(message)),cipher.final()]);
    const head = Buffer.from("2131000000000000000000090000002a","hex");
    head.writeUInt16BE(32+data.length,2);
    const socket = createSocket("udp4");
    socket.send(Buffer.concat([head,hash(head,token,data),data]),cloud,"127.0.0.1",()=>socket.close());
}

try {
    await mount(base+"/", undefined, w=>installCanvas(w,{width:800,height:600,dpr:1,left:0,top:64}));
    await waitFor(()=>find("#status")?.textContent==="idle" && find("#stats").textContent.includes("86%"));
    await waitFor(()=>find("#map")?.width===800);
    const pixels = ()=>find("#map").getContext("2d").getImageData(0,0,800,600).data;
    const previous = pixels();
    const binary = await readFile("../../backend/test/lib/robots/roborock/res/map/S6_FW2652_with_active_segment_and_no_mop_zone.bin");
    const response = await fetch("http://127.0.0.1:"+upload+"/api/miio/fds_upload_handler/map.bin",{
        method:"PUT",body:gzipSync(binary),redirect:"error"
    });
    assert.equal(response.status,200);
    await waitFor(()=>pixels().some((v,i)=>previous[i]!==v));
    assert.equal(find("#map-error").textContent,"");
    await action("start");
    await waitFor(()=>!find("#commands").disabled);
    push();
    await waitFor(()=>find("#status").textContent==="cleaning" && find("#stats").textContent.includes("73%"));
    await action("pause");
    await waitFor(()=>find("#snacks").textContent.includes("synthetic busy"));
    assert.equal(find("#status").textContent,"cleaning");
    assert.equal(find("#basic-pause").disabled,false);
    await route("/valetudo/timers");
    await action("timer-add");
    await waitFor(()=>find("#timer-action"));
    const select = (id,value)=>{
        const input = find("#"+id);
        input.value=value;
        assert.equal(input.value,value);
        input.dispatchEvent(new window.Event("change",{bubbles:true}));
    };
    select("timer-action","segment_cleanup");
    await waitFor(()=>find("#timer-order"));
    await click("#timer-enabled");
    for (const [id,name] of [[17,"Study"],[16,"Hall"]]) {
        const selector='[data-segment="'+id+'"]';
        await waitFor(()=>find(selector)?.closest("li").textContent.includes(name));
        await click(selector);
    }
    await click("#timer-order");
    select("timer-iterations","2");
    await action("timer-save");
    await waitFor(()=>find(".timer-card"));
    const [timer]=Object.values(await (await fetch(base+"/api/v2/timers")).json());
    assert.equal(timer.enabled,false);
    assert.deepEqual(timer.action.params,{segment_ids:["17","16"],iterations:2,custom_order:true});
    const card=find(".timer-card");
    await action("timer-execute");
    await action("timer-execute-confirm");
    await waitFor(()=>!card.isConnected);
    console.log("Wasm S7 map update, start, battery push, rejected pause and ordered room timer passed");
    process.exit(0);
} catch(error) {
    console.error(error);
    process.exit(1);
}
