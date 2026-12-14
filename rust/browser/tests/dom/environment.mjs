// Supply DOM types and local Wasm fetch support in Node.
import "./wasm-fetch.mjs";
// The application and its generated bindings are loaded unchanged.
import {Browser} from "happy-dom";
import {EventSource} from "eventsource";
import {setTimeout as sleep} from "node:timers/promises";
import assert from "node:assert/strict";

export async function mount(url, theme, setup, moduleURL) {
    const browser=new Browser({settings:{disableCSSFileLoading:true,disableJavaScriptFileLoading:true,disableJavaScriptEvaluation:true,disableIframePageLoading:true}});
    const page=browser.newPage();
    await page.goto(url);
    return loadWasm(page,theme,setup,moduleURL);
}

export async function loadWasm(page,theme,setup,moduleURL) {
    const window=page.mainFrame.window;
    const {document}=window;
    Object.assign(globalThis,{window,document,EventSource});
    for(const key of ["Window","Element","HTMLInputElement","HTMLDialogElement","HTMLSelectElement","HTMLTextAreaElement","HTMLCanvasElement","HTMLElement","KeyboardEvent","MouseEvent","Headers","Response"]){
        globalThis[key]=window[key];
    }
    const html=document.documentElement.outerHTML;
    assert.match(html,/type="module" src=".\/valetudo.js"/);

    if(theme)window.localStorage.setItem("palette-mode",JSON.stringify(theme));
    setup?.(window,page);
    await import(moduleURL ?? "../../target/assets/valetudo.js");
    return window;
}
export const find=s=>document.querySelector(s);
export async function waitFor(check,ms=3500){
    const start=Date.now();
    while(Date.now()-start<ms){
        if(check())return;
        await sleep(15);
    }
    throw Error("Timed out waiting for "+check+"\n"+document.body.innerText.slice(0,500));
}
export async function click(s){
    await waitFor(()=>find(s)&&!find(s).disabled);
    find(s).click();
    await sleep(20);
}
export function fill(id,text){
    const input=document.getElementById(id);
    assert.ok(input,id);
    input.value=text;
    input.dispatchEvent(new window.Event("input",{bubbles:true}));
}
export async function route(path){
    window.location.hash="#"+path;
    await sleep(25);
}
