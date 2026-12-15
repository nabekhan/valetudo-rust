// Exercise actual Express handlers with isolated local transports.
const assert=require("node:assert/strict");
const path=require("node:path");
const fs=require("node:fs");
const {once,EventEmitter}=require("node:events");
const http=require("node:http");
const read=require("node:module").createRequire(path.resolve(process.env.VALETUDO_ORIGINAL,"backend/lib/index.js"));
const express=read("express");
const logger=read("./Logger");
logger.warn=logger.info=logger.error=()=>{};
const stub=(id,exports)=>{require.cache[read.resolve(id)]={loaded:true,exports}};
stub("./robots/midea/MideaConst",{});
for(const module of ["Dummycloud","MiioSocket","RetryWrapper"])stub("./miio/"+module,class {});
require("node:dgram").createSocket=()=>({bind(){}});
const Cloud=read("./msmart/MSmartDummycloud");
const Midea=read("./robots/midea/MideaValetudoRobot");
const Miio=read("./robots/MiioValetudoRobot");
const events=[];
const server=new EventEmitter();
server.listen=()=>{};
require("node:https").createServer=()=>server;
Cloud.prototype.setupMQTT=()=>{};
new Cloud({
    dummyClientCert:"fixture",dummyClientKey:"fixture",
    onUpload:(part,data)=>events.push(["upload",part,data]),
    onEvent:(type,value)=>events.push(["tracking",type,value])
});
const [cloud]=server.listeners("request");
const app=express();
app.use(express.json());
Midea.prototype.initModelSpecificWebserverRoutes.call(Object.create(Midea.prototype),app);

class LocalRobot extends Miio {
    getModelDetails(){return {supportedAttachments:[],supportedDockComponents:[]}}
    get localSecret(){return Buffer.alloc(16)}
    get cloudSecret(){return Buffer.alloc(16)}
    get deviceId(){return 1}
    async handleUploadedFDSData(data,query,params){
        events.push(["fds",params.filename,query,data.toString()]);
    }
}
const createServer=http.createServer;
http.createServer=()=>server;
const robot=new LocalRobot({config:{get:key=>key==="embedded"?false:{}},valetudoEventStore:{}});
http.createServer=createServer;
const miio=express();
robot.initModelSpecificWebserverRoutes(miio);

async function replay(){
    const cases=JSON.parse(fs.readFileSync("cloud.json"));
    const output=[];
    for(const [name,router] of Object.entries({MSmartDummycloud:cloud,MideaValetudoRobot:app,MiioValetudoRobot:miio,fds:robot.expressApp})){
        const listener=createServer(router).listen(0,"127.0.0.1");
        await once(listener,"listening");
        try{
            for(const row of cases.filter(c=>c.service===name)){
                const payload=row.body===null?"":JSON.stringify(row.body);
                const req=http.request({
                    hostname:"127.0.0.1",port:listener.address().port,path:row.path,
                    method:row.method,headers:{"content-type":"application/json",host:row.host,nonce:"fixture","content-length":Buffer.byteLength(payload)}
                });
                req.end(payload);
                const [res]=await once(req,"response");
                let text="";
                res.setEncoding("utf8");
                for await(const chunk of res)text+=chunk;
                const data=(res.headers["content-type"]??"").includes("application/json")?JSON.parse(text):text;
                output.push({index:row.index,status:res.statusCode,data,events:events.splice(0)});
            }
        }finally{
            listener.close();
        }
    }
    fs.writeFileSync("cloud-original.json",JSON.stringify(output));
}
replay().then(()=>process.exit(0),err=>{console.error(err);process.exit(1)});
