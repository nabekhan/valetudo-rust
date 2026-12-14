// Run the checkout's tracker mixer offline. Emit 256 stereo frames from
// every render block, crossing the song's order jump.
import {readFileSync} from "node:fs";
import {gunzipSync} from "node:zlib";
import {src,originalRequire} from "./original.mjs";
const ts=originalRequire("typescript");
const code=ts.transpileModule(readFileSync(src+"/util/XmPlayer.ts","utf8"),{
    compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2020}
}).outputText;
const Player=new Function("exports",code+";return exports.XmPlayer;")({});
const player=new Player();
const bytes=gunzipSync(readFileSync(src+"/assets/raw/keygen.xm.gz"));
if(!await player.load(Uint8Array.from(bytes).buffer))throw Error("Invalid XM");
process.stdout.write(bytes);
const channels=[new Float32Array(4096),new Float32Array(4096)];
for(let i=0;i<750;i++){
    player.mix({outputBuffer:{getChannelData:index=>channels[index]}});
    for(const channel of channels)process.stdout.write(Buffer.from(channel.buffer,0,256*4));
}
