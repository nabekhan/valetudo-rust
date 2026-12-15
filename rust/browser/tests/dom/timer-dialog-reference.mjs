// Exercise the real checkout's React dialog, including its local state,
// MUI menu handling and validation. Only the query snapshots are supplied.
import assert from "node:assert/strict";
import {Window} from "happy-dom";

import {setTimeout as sleep} from "node:timers/promises";
import {originalRequire} from "../original.mjs";
import {scheduleReference} from "./controls-reference.mjs";
import {waitFor} from "./environment.mjs";

export async function originalDialog(data,template,labels){
    globalThis.window=new Window({width:1200,height:800});
    globalThis.document=window.document;
    for(const key of ["DocumentFragment","Element","Node","HTMLElement","MutationObserver","HTMLInputElement","Event","MouseEvent","getComputedStyle","requestAnimationFrame","cancelAnimationFrame"]){
        globalThis[key]=window[key];
    }
    const React=originalRequire("react");
    const {createRoot}=originalRequire("react-dom/client");
    const oracle=scheduleReference(data);
    const host=document.body.appendChild(document.createElement("div"));
    const root=createRoot(host);
    const all=selector=>[...document.querySelectorAll(selector)];
    const click=async el=>{el.click();await sleep(25)};
    const fill=async(el,value)=>{
        // Use the native setter so React observes the same input event as typing.
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,"value").set.call(el,value);
        el.dispatchEvent(new Event("input",{bubbles:true}));
        el.dispatchEvent(new Event("change",{bubbles:true}));
        await sleep(25);
    };
    const choose=async(index,label)=>{
        const menu=all('[role="combobox"]')[index];
        menu.dispatchEvent(new MouseEvent("mousedown",{bubbles:true,button:0}));
        const choice=()=>all("[role=option]").find(node=>node.textContent===label);
        await waitFor(choice);
        await click(choice());
        await waitFor(()=>!document.querySelector("[role=listbox]"));
    };
    const save=()=>all("button").find(node=>node.textContent==="Save");
    let submitted;
    try{
        root.render(React.createElement(oracle.Editor,{
            timerInLocalTime:structuredClone(template),timerProperties:data["/timers/properties"],
            onSave:timer=>{submitted=timer},onCancel:()=>assert.fail("Unexpected cancel")
        }));
        await waitFor(()=>save()&&!save().disabled);
        const checkboxes=()=>all("input[type=checkbox]");
        await click(checkboxes()[0]);
        const observed=[];
        for(const label of labels){
            await fill(all("input")[1],label);
            observed.push(all("input")[1].value);
        }
        await fill(all("input")[1],"Early <kitchen> & dining room");
        await click(all("[aria-label=Sunday]")[0]);
        await fill(all("input[type=time]")[0],"00:01");
        await click(checkboxes()[1]);
        await choose(0,"High");
        await choose(1,"Medium");
        await click(checkboxes()[2]);
        await click(checkboxes()[3]);
        await choose(2,"Vacuum then Mop");
        await click(checkboxes()[1]);
        await click(checkboxes()[1]);
        await choose(3,"Segment cleanup");
        assert.ok(save().disabled);
        await choose(4,"2 Iterations");
        await click(checkboxes()[4]);
        await click(all("[aria-label=add]")[1]);
        assert.ok(!save().disabled);
        await click(all("[aria-label=add]")[0]);
        await click(all("[aria-label=remove]")[0]);
        await click(all("[aria-label=add]")[0]);
        await click(save());
        await waitFor(()=>submitted);
        const card=await exerciseCard(root,React,oracle,data,click,all);
        return {oracle,observed,card,expected:oracle.convertTimer(submitted,new Date().getTimezoneOffset())};
    }finally{
        root.unmount();
        await window.happyDOM.close();
    }
}

async function exerciseCard(root,React,oracle,data,click,all){
    const timer=structuredClone(data["/timers"].aaa);
    const calls=[];
    const steps=[];
    root.render(React.createElement(oracle.Card,{
        timer,timerProperties:data["/timers/properties"],
        onExecNow:()=>calls.push(oracle.request("sendTimerAction",timer.id,"execute_now")),
        onDelete:()=>calls.push(oracle.request("deleteTimer",timer.id)),
        onSave:value=>calls.push(oracle.request("sendTimerUpdate",
            oracle.convertTimer(value,new Date().getTimezoneOffset())))
    }));
    const closed=()=>!document.querySelector('[role="dialog"]');
    await waitFor(()=>closed()&&all("button").length===3);
    for(const [action,index,choices] of [
        ["edit",1,["Cancel","Save"]],
        ["execute",2,["Escape","No","Yes"]],
        ["delete",0,["Escape","No","Yes"]]
    ]){
        for(const choice of choices){
            const before=calls.length;
            await click(all("button")[index]);
            await waitFor(()=>!closed());
            const dialog=document.querySelector('[role="dialog"]');
            if(choice==="Escape"){
                dialog.dispatchEvent(new window.KeyboardEvent("keydown",{key:"Escape",bubbles:true}));
            }else{
                const button=()=>all('[role="dialog"] button').find(b=>b.textContent===choice);
                await waitFor(()=>button()&&!button().disabled);
                await click(button());
            }
            await waitFor(closed);
            assert.equal(calls.length-before,Number(["Save","Yes"].includes(choice)));
            steps.push([action,choice,await Promise.all(calls.slice(before))]);
        }
    }
    return steps;
}
