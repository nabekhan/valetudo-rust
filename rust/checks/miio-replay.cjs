// Run upstream routing and retry machinery against a disposable loopback socket.
const {createRequire} = require("node:module");
const {resolve} = require("node:path");
const read = createRequire(resolve(process.env.VALETUDO_ORIGINAL,"backend/lib/index.js"));
const logger = read("./Logger");
for (const level of ["info","trace","warn","debug","error"]) logger[level]=()=>{};
const robots = read("./robots");
const MiioSocket = read("./miio/MiioSocket");
const RetryWrapper = read("./miio/RetryWrapper");
const Base = read("./core/ValetudoRobot");
const Router = read("./webserver/RobotRouter");
const Robot = read("./robots/roborock/RoborockValetudoRobot");
Object.setPrototypeOf(Robot,Base);
const robot = new robots.RoborockS7ValetudoRobot({config:{get:()=>false}});
robot.pollMap=()=>{};
const router = new Router({robot,validator:(req,res,next)=>next()});
const socket = require("node:dgram").createSocket("udp4");
socket.bind(0,"127.0.0.1",async()=>{
    const token=Buffer.alloc(16,41);
    robot.localSocket=new RetryWrapper(new MiioSocket({
        socket, token, deviceId:9, name:"local", isCloudSocket:false,
        rinfo:{address:"127.0.0.1",port:Number(process.argv[2])}
    }),()=>token);
    robot.dummyCloud={miioSocket:{connected:false}};
    const lines=require("node:readline").createInterface({input:process.stdin});
    for await (const line of lines) {
        const {method,url,body}=JSON.parse(line);
        const result=await new Promise((resolve,reject)=>{
            const res={
                code:200,
                status(code){this.code=code;return this;},
                sendStatus(code){resolve([code,null]);},
                send(value){resolve([this.code,value]);},
                json(value){resolve([this.code,value]);}
            };
            router.getRouter()({url,path:url,method,body},res,reject);
        });
        process.stdout.write(JSON.stringify(result)+"\n");
    }
    router.shutdown();
    await robot.localSocket.shutdown();
    await Base.prototype.shutdown.call(robot);
    process.exit(0);
});
