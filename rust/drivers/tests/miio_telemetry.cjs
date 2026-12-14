// Run vendor reducers with a local event sink instead of the MiIO transport.
const root = "../../../backend/lib/";
const Logger = require(root + "Logger");
Logger.info = Logger.warn = Logger.error = () => {};
require(root + "utils/Tools").IS_LOWMEM_HOST = () => false;
const Base = require(root + "core/ValetudoRobot");
const model = process.argv[2];
const family = model.match(/^(Roborock|Dreame|Viomi)/)[1];
const prefix = root + "robots/" + family.toLowerCase() + "/";
const Robot = require(prefix)[model];
Object.setPrototypeOf(require(prefix + family + "ValetudoRobot"), Base);
const events = [];
let polls = 0;
const r = new Robot({
    config:{get:()=>false},
    valetudoEventStore:{
        raise:e => events.push(e.message ?? e.id),
        setProcessed:id => events.push("processed:" + id)
    }
});
r.pollMap = () => polls++;
r.onStateAttributesUpdated(() => events.push("attributes"));
r.onMapUpdated(() => events.push("map"));
const range = n => Array.from({length:n}, (_, i) => i);
const props = rows => rows.map(([siid,piid,value]) => ({siid,piid,value}));
function* samples() {
    if (family === "Roborock") {
        for (const state of [...range(32), 100, 101, 103, "8", "08", null]) {
            yield {state, battery:100, in_cleaning:1, error_code:9};
        }
        for (const code of [0,1,2,3,4,5,7,9,32,40,99,100,255,"1",null]) {
            yield {state:3, battery:12};
            yield {state:12,error_code:code};
        }
        for (const value of [0,1,2,3,4,10,64,101,102,105,108,109,201,202,204,255,null]) {
            yield {fan_power:value, water_box_mode:value, map_status:value, lab_status:value,
                water_box_status:value, water_box_carriage_status:value};
        }
    } else if (family === "Viomi") {
        for (const state of [...range(10),"3","03",null]) {
            yield {run_state:state, battary_life:100, mode:0};
        }
        for (const code of [...range(41).map(i=>i+500),2101,2102,2103,2104,2105,"500","0500",null]) {
            yield {run_state:1, mode:0};
            yield {err_state:code, battary_life:25};
        }
        for (const value of [0,1,2,3,4,5,6,11,12,13,14,99,null]) {
            yield {box_type:value, mop_type:value, suction_grade:value, water_grade:value, is_mop:value};
        }
    } else {
        for (const value of [...range(30),42,99]) {
            yield props([[4,1,value],[4,7,value%8],[3,2,2],[3,1,70],[4,25,value]]);
        }
        for (const code of ["0","1","2","9","68","114","122","1,2","0,9","9,0","68,9,122","999","0"]) {
            yield props([[4,18,code]]);
        }
        for (const value of [0,1,2,3,4,5,6,7,8,15,99,255]) {
            yield props([[4,4,value],[4,5,value],[4,6,value],[4,23,value],[27,1,value],[27,2,value],[27,3,value],[27,4,value]]);
        }
    }
}
for (const input of samples()) {
    let error;
    polls = 0;
    try {r.parseAndUpdateState(input);} catch(e) {error = e.message;}
    console.log(JSON.stringify({input, attributes:r.state.attributes, polls, events:events.splice(0), error,
        lab:r.labStatus, map:r.mapStatus}));
}
