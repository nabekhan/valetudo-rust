// Differential negative cases. Invoke original Express routers with a rejecting
// capability so no fixture can trigger a command or access the host.
const fs = require("node:fs");
const path = require("node:path");
const assert = require("node:assert/strict");
process.env.VALETUDO_LOG_PATH = path.resolve(__dirname,"../target/http-errors.log");
const root = path.resolve(__dirname, "../../../backend/lib");
const CapabilitiesRouter = require(root + "/webserver/CapabilitiesRouter");
const names = [...new Set(require("../src/profiles.json").catalog.map(c => c.name))].sort();
const calls = [];
const methods = new Set();
for (const file of fs.readdirSync(root+"/webserver/capabilityRouters").filter(f=>f.endsWith("Router.js"))) {
    const code = fs.readFileSync(root+"/webserver/capabilityRouters/"+file, "utf8");
    for (const [,method] of code.matchAll(/this\.capability\.(\w+)\(/g)) methods.add(method);
}
const capabilities = names.map(name => {
    const capability = {getType:() => name};
    for (const method of methods) {
        capability[method] = (...args) => {
            calls.push([method,args]);
            throw new Error("offline");
        };
    }
    return capability;
});
const router = new CapabilitiesRouter({robot:{capabilities},validator:(req,res,next)=>next()}).getRouter();
async function record(method, name, body, resource="") {
    calls.length=0;
    const url="/"+name+(resource ? "/"+resource : "");
    const result = await new Promise(resolve=>{
        const res={
            code:200,
            status(code){this.code=code;return this;},
            sendStatus(code){resolve([code,null]);},
            json(value){resolve([this.code,value]);}
        };
        router({url,method,body},res,err=>resolve(err ? [500,null] : null));
    });
    return {method,name,resource,body,result,calls:calls.slice()};
}
async function run(){
    const cases=[];
    for (const name of names){
        cases.push(await record("GET",name,null));
        cases.push(await record("GET",name,null,"properties"));
        cases.push(await record("PUT",name,{action:"invalid"}));
    }
    for (const [name,body] of [
        ["WifiConfigurationCapability",{credentials:null}],
        ["WifiConfigurationCapability",{credentials:{type:"wpa2_psk"}}],
        ["GoToLocationCapability",{action:"goto",coordinates:null}],
        ["ZoneCleaningCapability",{action:"clean",zones:[null]}],
        ["MapAnnotationsCapability",[{}]],
        ["MapAnnotationsCapability",[{points:[{x:1,y:2}]}]],
        ["CombinedVirtualRestrictionsCapability",{virtualWalls:[{}],restrictedZones:[]}],
        ["CombinedVirtualRestrictionsCapability",{virtualWalls:[],restrictedZones:[null]}],
        ["HighResolutionManualControlCapability",{action:"move",vector:null}],
        ["HighResolutionManualControlCapability",{action:"move",vector:{velocity:2,angle:0}}],
        ["MapSegmentEditCapability",{action:"split_segment",segment_id:"s",pA:{},pB:{}}],
        ["DoNotDisturbCapability",{start:true,end:true}],
    ]) cases.push(await record("PUT",name,body));
    const file=path.join(__dirname,"http_errors.json");
    const output="[\n"+cases.map(v=>JSON.stringify(v)).join(",\n")+"\n]\n";
    if (process.argv.includes("--check")) assert.equal(fs.readFileSync(file,"utf8"),output);
    else fs.writeFileSync(file,output);
    console.log(cases.length, "HTTP error and rejection cases across", names.length, "registered capabilities");
}
run().catch(err=>{console.error(err);process.exitCode=1;});
