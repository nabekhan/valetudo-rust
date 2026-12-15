// A deterministic stream reports buffered byte counts at each publish.
// The native counterpart holds a QoS 1 acknowledgement to create the same load.
const path = require("node:path");
const read = require("node:module").createRequire(path.resolve(process.env.VALETUDO_ORIGINAL,"backend/lib/index.js"));
read("./Logger").warn = () => {};
const Controller = read("./mqtt/MqttController");
const Cache = read("./utils/KeyValueDeduplicationCache");
const limit = 1024*1024;

async function scenario(bytes) {
    const writes = [];
    const steps = [];
    const controller = Object.assign(Object.create(Controller.prototype), {
        client: {connected:true, disconnecting:false, stream:{writableLength:bytes}},
        asyncClient: {publish:async (topic,message)=>writes.push([topic,message])},
        messageDeduplicationCache: new Cache({}),
        stats: {messages:{count:{sent:0},bytes:{sent:0}}}
    });
    const send = async value => {
        await controller.publish("lab/unit/sample",value,{qos:1,retain:true});
        const {count,bytes} = controller.stats.messages;
        steps.push([count.sent,bytes.sent]);
    };
    await send("🧹");
    controller.client.stream.writableLength=0;
    await send("🧹");
    await send("🧹");
    await send("next");
    controller.client.connected=false;
    await send("offline");
    return {steps,writes};
}
(async()=>{
    const results=[];
    for (const bytes of [limit,limit+1]) results.push(await scenario(bytes));
    console.log(JSON.stringify(results));
})();
