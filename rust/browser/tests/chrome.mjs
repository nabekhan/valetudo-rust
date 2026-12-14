// CDP over anonymous pipes. No listening debugging port or persistent browser profile.
import {spawn} from "node:child_process";
import {mkdtempSync,rmSync} from "node:fs";
import {resolve} from "node:path";
import {once} from "node:events";
import {setTimeout as sleep} from "node:timers/promises";

export async function browser(test) {
    const profile=mkdtempSync(resolve("target/chrome-"));
    const exe=process.env.CHROME || (process.platform==="darwin"?"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome":"chromium");
    const chrome=spawn(exe,[
        "--headless", "--remote-debugging-pipe", "--no-first-run","--no-default-browser-check",
        "--disable-background-networking","--disable-sync","--disable-component-update","--disable-default-apps",
        "--disable-extensions","--disable-breakpad","--disable-crash-reporter","--password-store=basic","--use-mock-keychain",
        "--no-proxy-server","--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
        "--user-data-dir="+profile,"about:blank"
    ],{env:{HOME:profile,TMPDIR:profile,PATH:process.env.PATH},stdio:["ignore","ignore","pipe","pipe","pipe"]});
    const errors=[],requests=[],events=[];
    let stderr="",seq=0,buffer="";
    const pending=new Map();
    chrome.stderr.on("data",b=>stderr+=b);
    chrome.on("exit",(code,signal)=>{
        for(const request of pending.values())request.reject(Error("Browser exit "+signal+" "+code+" "+stderr.slice(-1000)));
    });
    chrome.stdio[4].setEncoding("utf8");
    chrome.stdio[4].on("data",chunk=>{
        buffer+=chunk;
        const messages=buffer.split("\0");
        buffer=messages.pop();
        for(const line of messages){
            const msg=JSON.parse(line);
            if(msg.id){
                const p=pending.get(msg.id);
                pending.delete(msg.id);
                if(msg.error)p.reject(Error(msg.error.message));else p.resolve(msg.result);
            }else if(msg.method==="Network.requestWillBeSent"){
                const {url,method,postData}=msg.params.request;
                if(url.startsWith("http://127.0.0.1:")&&new URL(url).pathname.startsWith("/api/")){
                    requests.push({method,path:new URL(url).pathname,postData});
                }
            }else if(msg.method==="Network.eventSourceMessageReceived"){
                events.push(msg.params.eventName);
            }else if(msg.method==="Runtime.exceptionThrown"||msg.method==="Log.entryAdded"&&msg.params.entry.level==="error"){
                errors.push(msg.params.exceptionDetails?.exception?.description??msg.params.entry?.text??msg.method);
            }
        }
    });
    let sessionId;
    function call(method,params={}){
        return new Promise((resolve,reject)=>{
            const id=++seq;
            pending.set(id,{resolve,reject});
            chrome.stdio[3].write(JSON.stringify({method,id,params,sessionId})+"\0");
        });
    }
    async function evaluate(expression){
        const {result,exceptionDetails}=await call("Runtime.evaluate",{expression,returnByValue:true,awaitPromise:true});
        if(exceptionDetails)throw Error(exceptionDetails.exception?.description??exceptionDetails.text);
        return result.value;
    }
    async function until(condition,timeout=6500){
        const start=Date.now();
        while(Date.now()-start<timeout){
            try {if(await evaluate("Boolean("+condition+")"))return;}catch(e){if(!/context/i.test(e.message))throw e}
            await sleep(35);
        }
        throw Error("Timeout for "+condition+"\n"+(await evaluate("document.body?.innerText.slice(0,600)"))+"\n"+errors.join("\n"));
    }
    const click=async selector=>{await until('document.querySelector('+JSON.stringify(selector)+')?.matches(":not(:disabled)")');await evaluate('document.querySelector('+JSON.stringify(selector)+').click();true')};
    const fill=(id,value)=>evaluate(`(()=>{const e=document.getElementById(${JSON.stringify(id)});e.value=${JSON.stringify(value)};e.dispatchEvent(new Event("input",{bubbles:true}));})()`);
    const timeout=setTimeout(()=>chrome.kill(),115000);
    try{
        const {targetId}=await call("Target.createTarget",{url:"about:blank"});
        sessionId=(await call("Target.attachToTarget",{targetId,flatten:true})).sessionId;
        await call("Runtime.enable");
        await call("Log.enable");
        await call("Page.enable");
        await call("Network.enable");
        return await test({call,evaluate,until,click,fill,errors,requests,events});
    }finally{
        clearTimeout(timeout);
        if(chrome.exitCode===null&&!chrome.signalCode){
            const done=once(chrome,"exit");
            chrome.kill();
            await done;
        }
        rmSync(profile,{recursive:true,force:true,maxRetries:3});
    }
}
