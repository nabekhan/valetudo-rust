// Construct each original model with inert transports. All state reductions,
// dock components, preset lookups and error transitions use the upstream code.
const root = "../../../backend/lib/";
const midea = root + "robots/midea/";
require.cache[require.resolve(midea+"MideaConst")] = {loaded:true,exports:{}};
const Cloud = require(root+"msmart/MSmartDummycloud");
Cloud.prototype.setupMQTT = Cloud.prototype.setupHTTP = () => {};
require(root+"Logger").warn = () => {};
const models = require(midea);
for (const [model, Robot] of Object.entries(models)) {
    const legacy = model.includes("E20");
    const error = legacy ? 11 : 9;
    const steps = [
        {work_status:error}, {error_type:1}, {error_desc:2}, {error_desc:3},
        {work_status:1}, {work_status:error, error_type:2, error_desc:255},
        {work_status:1, job_state:1},
        ...Array.from({length:26}, (_, work_status) => ({work_status})),
        {work_status:12, battery_percent:100}, {work_status:12, battery_percent:0},
        {work_status:1, job_state:0},
        ...[0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,47,48,49,50,51,52,53,54,79,80,81,82,83,84,85,86,87,88,89,90,255]
            .map(station_work_status => ({station_work_status})),
        ...[11,12,13,105,106,121,128,129,152,255,0].map(station_error_code => ({station_error_code})),
        ...[0,1,2,3,4,5,6,7,8,9,10,11,12,99].map(x => ({fan_level:x, mopMode:x, water_level:x})),
        {work_status:"5"}, {station_work_status:"4"}, {work_status:error,error_type:"1",error_desc:"2"},
        {error_type:null,error_desc:null}, {work_status:1}, {station_error_code:106},
        {station_error_code:null}, {station_work_status:null}, {work_status:16},
        {work_status:null}, {elevator_switch:true}, {elevator_switch:2}, {elevator_switch:false}
    ];
    const events = [];
    const r = new Robot({config:{get:()=>false}, valetudoEventStore:{raise:e=>events.push(e.message)}});
    r.pollMap = () => events.push("poll");
    r.onStateAttributesUpdated(() => events.push("attributes"));
    for (const data of steps) {
        r.parseAndUpdateState(data);
        console.log(JSON.stringify({model, data, attributes:r.state.attributes, events:events.splice(0)}));
    }
}
