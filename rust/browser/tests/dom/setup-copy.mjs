// The production Wasm embeds HTML. Check it against the same Markdown
// pipeline as HelpDialog without shipping a Markdown interpreter.
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import React from "react";
import {renderToStaticMarkup} from "react-dom/server";
import Markdown from "react-markdown";
import gfm from "remark-gfm";
import raw from "rehype-raw";
import {Window} from "happy-dom";

const window=new Window();
const read=path=>readFileSync(path,"utf8");
const parse=html=>{
    const node=window.document.createElement("div");
    node.innerHTML=html;
    return node;
};
const normalize=text=>text.replace(/\s+/g," ").trim();
const contents=node=>[...node.querySelectorAll("h3,h4,p,li,strong,a")].map(el=>[
    el.localName,normalize(el.textContent),el.getAttribute("href")
]);
const cases=[
    ["Timers","valetudo/timers/res/TimersHelp"],["Consumables","robot/res/ConsumablesHelp"],
    ["about","valetudo/res/AboutText"],["help","valetudo/res/HelpText"],["updater","valetudo/res/UpdaterHelp"],
    ["privacy","components/list_menu/res/Duststreaming"],
    ...["SegmentEdit","VirtualRestrictionEdit","MapAnnotations"].map(name=>[name,"map/res/"+name+"Help"]),
    ...["MapManagement","MapUtilities"].map(name=>[name,"options/res/"+name+"Help"])
];
for(const [file,path] of cases){
    const source=read("../../frontend/src/"+path+".ts").split(String.fromCharCode(96))[1];
    const original=parse(renderToStaticMarkup(React.createElement(Markdown,{remarkPlugins:[gfm],rehypePlugins:[raw]},source)));
    const copy=parse(read("src/web/copy/"+file+".html"));
    // The <h2> lives in the Rust dialog header.
    assert.deepEqual(contents(copy),contents(original),path);
}
const sprite=parse(read("web/icons.svg"));
for(const symbol of ["SignalWifiOff","SignalWifi0Bar","SignalWifi1Bar","SignalWifi2Bar","SignalWifi3Bar","SignalWifi4Bar",
    "LinkOff","Link","Sync","Warning","SyncLock","SyncProblem","SyncDisabled","VerifiedUser","GppBad"]){
    assert.ok(sprite.querySelector("#"+symbol+" path"),symbol);
}
console.log("11 about, help and privacy texts matched original React Markdown, 15 status icons resolved");
await window.happyDOM.close();
