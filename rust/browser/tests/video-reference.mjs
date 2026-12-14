// Snapshot the installed frontend software decoder on a synthetic MPEG-TS.
import assert from "node:assert/strict";
import {readFileSync,writeFileSync} from "node:fs";
import {root} from "./original.mjs";
import {pathToFileURL} from "node:url";
const {Canvas2DRenderer,MPEG1Video,TSDemuxer}=await import(pathToFileURL(root+"/node_modules/jsmpeg/dist/index.js"));
const decoder=new MPEG1Video({decodeFirstFrame:false});
const ts=new TSDemuxer();
const frames=[];
decoder.connect({
    enabled:true,
    resize(width,height){this.width=width;this.height=height},
    render(y,cb,cr){
        const rgba=new Uint8ClampedArray(this.width*this.height*4).fill(255);
        Canvas2DRenderer.prototype.YCbCrToRGBA.call(this,y,cb,cr,rgba);
        frames.push(rgba.reduce((hash,b)=>Math.imul(hash^b,16777619)>>>0,2166136261));
    }
});
ts.connect(0xe0,decoder);
ts.write(new Uint8Array(readFileSync("tests/camera.mpegts")));
while(decoder.decode()){}
assert.equal(frames.length,12);
assert.ok(new Set(frames).size>1);
const path="tests/camera-hashes.json";
if(process.argv.includes("--check"))assert.deepEqual(frames,JSON.parse(readFileSync(path)));
else writeFileSync(path,JSON.stringify(frames)+"\n");
console.log("Original JSMpeg decoded",frames.length,"frames",frames);
