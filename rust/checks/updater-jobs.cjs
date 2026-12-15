// Keep Updater, providers and state classes intact. Substitute only the
// asynchronous job boundary and the ten-minute clock. No network or restart.
const assert=require("node:assert/strict");
const fs=require("node:fs");
const path=require("node:path");
const read=require("node:module").createRequire(path.resolve(process.env.VALETUDO_ORIGINAL,"backend/lib/index.js"));
read("./Logger").warn=()=>{};
const Updater=read("./updater/Updater");
const steps=read("./updater/lib/steps");
const states=read("./entities/core/updater");
const options={version:"next",releaseTimestamp:"2026-02-01T00:00:00.000Z",downloadUrl:"fixture",downloadPath:"stage",expectedHash:"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",changelog:"notes"};
let pending, configChanged;
for(const [name,step] of Object.entries(steps)){
    step.prototype.execute=function(){
        return new Promise((resolve,reject)=>{pending={name,step:this,resolve,reject}});
    };
}
let enabled=true;
const config={get:key=>key==="updater"?{enabled,updateProvider:{type:"github"}}:false,onUpdate:fn=>{configChanged=fn}};
const updater=new Updater({config,robot:{},phoenixManager:{}});
const rows=[];
function sample(){
    const row=JSON.parse(JSON.stringify(updater.state));
    assert.ok(Number.isFinite(Date.parse(row.timestamp)));
    delete row.timestamp;
    if("downloadPathFd" in row){
        assert.equal(fs.fstatSync(row.downloadPathFd).size,0);
        row.downloadPathFd="open";
    }
    rows.push(row);
}
async function finish(value,err){
    if(err)pending.reject(err);
    else pending.resolve(value);
    await new Promise(resolve=>setImmediate(resolve));
    sample();
}
async function run(){
    sample();
    for(const cmd of ["triggerDownload","triggerApply"]){
        assert.throws(()=>updater[cmd](),e=>{rows.push(e.message);return true;});
    }
    updater.triggerCheck(false);
    sample();
    await finish(null,{type:"download_failed",message:"Error while fetching releases"});
    for(const outcome of ["download","expire","apply"]){
        updater.triggerCheck(false);
        sample();
        assert.equal(pending.name,"ValetudoUpdaterCheckStep");
        await finish(new states.ValetudoUpdaterApprovalPendingState(options));
        updater.triggerDownload();
        sample();
        assert.equal(pending.name,"ValetudoUpdaterDownloadStep");
        pending.step.onProgressUpdate(50);
        sample();
        if(outcome==="download"){
            await finish(null,{type:"download_failed",message:"Error while downloading release binary"});
            continue;
        }
        const fd=fs.openSync("stage","wx",0o600);
        let expire;
        const timer=global.setTimeout;
        try {
            global.setTimeout=(fn,ms)=>{assert.equal(ms,600000);expire=fn;};
            await finish(new states.ValetudoUpdaterApplyPendingState({...options,downloadPathFd:fd}));
        }finally{global.setTimeout=timer;}
        assert.equal(typeof expire,"function");
        if(outcome==="expire"){
            expire();
            sample();
            assert.ok(!fs.existsSync("stage"));
        }else{
            updater.triggerApply();
            sample();
            assert.equal(pending.name,"ValetudoUpdaterApplyStep");
            await finish(null,{type:"unknown",message:"Error while applying downloaded update"});
        }
    }
    enabled=false;
    configChanged("updater");
    sample();
    assert.ok(!fs.existsSync("stage"));
    enabled=true;
    configChanged("updater");
    sample();
    console.log(JSON.stringify(rows));
}
run().catch(err=>{console.error(err);process.exitCode=1;});
