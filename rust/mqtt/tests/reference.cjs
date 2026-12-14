// Offline reference: exercise the upstream handles against an in-memory MQTT sink.
const fs = require("node:fs");
const backend = require("node:module").createRequire(require("node:path").resolve(__dirname, "../../../backend/lib/index.js"));
const Robot = backend("./robots/mock/MockValetudoRobot");
const Controller = backend("./mqtt/MqttController");
const Events = backend("./ValetudoEventStore");
const Anchor = backend("./mqtt/homeassistant/HassAnchor");
const Tools = backend("./utils/Tools");
Tools.GET_ZEROCONF_HOSTNAME = ()=>"valetudo-fixture.local";
Math.random = ()=>0.5;
const config = {
    get: key=>key==="mqtt" ? {
        enabled:true, identity:{identifier:"FixtureID"},customizations:{topicPrefix:"sample"},
        optionalExposedCapabilities:Object.keys(robot.capabilities)
    } : key==="debug"?{}:false,
    onUpdate:()=>{}
};
const valetudoEventStore=new Events({});
const robot=new Robot({config,valetudoEventStore});
Controller.prototype.connect=async function(){};
const controller=new Controller({config,robot,valetudoEventStore,valetudoHelper:{
    getFriendlyName:()=>"Fixture Vacuum",onFriendlyNameChanged:()=>{}
}});
const publications={};
controller.client={connected:false};
controller.asyncClient={
    publish:async (topic,message,opts)=>{
        if(Buffer.isBuffer(message))return;
        publications[topic]=message;
    },
    subscribe:async ()=>{},
    unsubscribe:async ()=>{}
};
(async()=>{
    await new Promise(resolve=>setImmediate(resolve));
    for(const attr of robot.state.attributes) {
        robot.state.upsertFirstMatchingAttribute(attr);
        await new Promise(resolve=>setImmediate(resolve));
    }
    controller.client.connected=true;
    await controller.hassAnchorProvider.getTopicReference(Anchor.REFERENCE.AVAILABILITY).post(controller.currentConfig.stateTopic);
    await controller.reconfigure(async()=>{
        await controller.robotHandle.configure();
        await controller.hassController.configure();
    });
    await controller.robotHandle.refresh();
    await new Promise(resolve=>setImmediate(resolve));
    // Event IDs are random. The Rust tests check the keyed payload separately.
    delete publications["sample/FixtureID/ValetudoEvents/valetudo_events"];
    // Extract only topic definitions from the original handle declarations.
    const schema = controller.robotHandle.children.map(node=>({
        name: node.topicName, label:node.friendlyName, kind:node.type,
        optional:node.constructor.OPTIONAL === true || undefined,
        properties:node.children.map(prop=>({
            name:prop.topicName, label:prop.friendlyName, datatype:prop.dataType,
            format:prop.format,unit:prop.unit,
            settable:prop.settable || undefined, command:prop.isCommand || undefined
        }))
    }));
    const save = (file,contents)=>{
        const data=JSON.stringify(contents,null,2)+"\n";
        if(process.argv.includes("--check")){
            require("node:assert/strict").equal(fs.readFileSync(file,"utf8"),data);
        }else{
            fs.writeFileSync(file,data);
        }
    };
    save(__dirname+"/../src/schema.json",schema);
    const fixture={subscriptions:Object.keys(controller.subscriptions),publications};
    save(__dirname+"/reference.json",fixture);
    process.exit();
})();
