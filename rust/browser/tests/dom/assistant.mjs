import assert from "node:assert/strict";
import {click,fill,find,route,waitFor} from "./environment.mjs";

export async function assistant(){
    await waitFor(()=>find("#welcome")?.open);
    await click("[data-action=hide]");
    await route("/valetudo/ai");
    await waitFor(()=>find("#thinking-label"));
    assert.equal(find("#thinking-label").textContent,"Initializing...");
    await waitFor(()=>find("#chat p.ai"));
    const input=find("#prompt"), button=find("#send");
    assert.equal(input.tagName,"TEXTAREA");
    assert.equal(document.activeElement,input);
    assert.ok(button.disabled);
    fill("prompt","    ");
    assert.ok(button.disabled);
    const enter=shiftKey=>input.dispatchEvent(new window.KeyboardEvent("keydown",{
        key:"Enter",bubbles:true,cancelable:true,shiftKey
    }));
    fill("prompt","union\n<img>");
    assert.equal(enter(true),true);
    assert.equal(find("#chat .user"),null);
    assert.equal(enter(false),false);
    await waitFor(()=>find("#chat .user"));
    assert.equal(find("#chat .user").textContent,"bobba\n<img>");
    assert.equal(find("#chat img"),null);
    assert.equal(find("#thinking-label").textContent,"Thinking...");
    assert.equal(find("#thinking").hidden,false);
    assert.ok(button.disabled);
    fill("prompt","PeEeNt");
    assert.ok(button.disabled);
    await waitFor(()=>!button.disabled);
    await click("#send");
    await waitFor(()=>find("#chat .ai .bird"));
    assert.ok(find("#chat .user .bird svg"));
    await click("#chat .ai .bird");
    assert.ok(find(".ai .bird.peent"));
    fill("prompt","bye");
    await click("#send");
    await waitFor(()=>input.disabled);
    assert.equal(button.textContent,"Reset");
    await click("#send");
    assert.equal(find("#chat p"),null);
    await waitFor(()=>find("#chat .ai"));
    assert.equal(document.querySelectorAll("#chat p").length,1);
    assert.ok(!input.disabled && button.disabled);
    const movie=async()=>{
        fill("prompt"," MovieNight ");
        await click("#send");
        await waitFor(()=>find("#movie img")?.getAttribute("style")?.includes("translate"));
        assert.equal(input.value,"");
        assert.equal(find("#chat .user"),null);
    };
    await movie();
    window.dispatchEvent(new window.KeyboardEvent("keydown",{key:"Escape"}));
    assert.equal(find("#movie"),null);
    await movie();
    await click("#movie img");
    assert.equal(find("#movie"),null);
    await movie();
    await route("/valetudo/help");
    await waitFor(()=>find(".general-help"));
    assert.equal(find("#movie"),null);
}
