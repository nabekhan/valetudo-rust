// Exercise startup with one or both Phoenix files interrupted.
const fs = require("node:fs");
const path = require("node:path");
const os = require("node:os");
const read = require("node:module").createRequire(path.resolve(process.env.VALETUDO_ORIGINAL,"backend/lib/index.js"));
const tmp=fs.mkdtempSync(path.join(os.tmpdir(),"recovery-"));
process.env.TMPDIR=tmp;
const logger=read("./Logger");
logger.info=logger.warn=logger.error=()=>{};
const Phoenix=read("./PhoenixManager");
const Store=read("./ValetudoEventStore");
const Robot=read("./robots/mock/MockValetudoRobot");
const mapPath=path.join(tmp,Phoenix.MAP_DUMP_FILENAME);
const eventsPath=path.join(tmp,Phoenix.EVENTS_DUMP_FILENAME);
const events=["later","earlier"].map(id=>({__class:"DustBinFullValetudoEvent",id,
    timestamp:"2026-01-01T00:00:00.000Z",processed:id==="earlier"}));
events.splice(1,0,{__class:"PendingMapChangeValetudoEvent",id:"pending_map_change",
    timestamp:"2026-01-01T00:00:00.000Z",processed:true});
process.env.VALETUDO_PHOENIX_CYCLE_DATA=JSON.stringify({generation:0,history:[
    {reason:"memory_usage",timestamp:100,metaData:{description:"fixture"}}]});
function attempt(badMap,badEvents) {
    const valetudoEventStore=new Store({});
    const robot=new Robot({config:{get:()=>false},valetudoEventStore});
    const position=()=>robot.state.map.entities.find(e=>e.type==="robot_position").points;
    const saved={...robot.state.map,layers:[],entities:[{__class:"PointMapEntity",type:"robot_position",points:[1230,1240]}]};
    fs.writeFileSync(mapPath,badMap?"{":JSON.stringify(saved));
    fs.writeFileSync(eventsPath,badEvents?"[":JSON.stringify(events));
    const phoenix=new Phoenix({robot,valetudoEventStore,doShutdown:async()=>{}});
    const snapshot=()=>valetudoEventStore.getAll().map(e=>[e.__class,e.processed,e.generation??null,events.some(v=>v.id===e.id)?e.id:null]);
    const restored=snapshot();
    if(!badEvents) {
        valetudoEventStore.setProcessed("later");
        valetudoEventStore.setProcessed("later");
    }
    phoenix.restoreState();
    return {badMap,badEvents,restored,after:snapshot(),position:position(),
        consumed:!fs.existsSync(mapPath)&&!fs.existsSync(eventsPath)};
}
try {
    process.stdout.write(JSON.stringify([[true,false],[false,true],[true,true],[false,false]].map(a=>attempt(...a))));
} finally {
    fs.rmSync(tmp,{recursive:true,force:true});
}
process.exit(0);
