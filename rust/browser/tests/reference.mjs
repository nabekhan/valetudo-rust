// Run with Node 24 from rust/browser. Only synthetic inputs are written.
import {readFileSync, writeFileSync} from "node:fs";
import {stripTypeScriptTypes} from "node:module";

function read(file) {
    return readFileSync(new URL("../../../frontend/src/" + file + ".ts", import.meta.url), "utf8");
}

// Link the original pure functions without bundling the React or DOM entry points.
const sources = [
    "api/RawMapData", "api/mapUtils", "colors", "map/utils/colors/ColorUtils",
    "map/utils/colors/MapAreaVertex", "map/utils/colors/MapAreaGraph",
    "map/utils/colors/FourColorTheoremSolver", "map/MapLayerManagerUtils",
    "map/MapLayerManager", "map/utils/simplify_js", "map/PathDrawer", "map/StructureManager",
    "map/structures/client_structures/LineClientStructure",
    "map/structures/client_structures/RampClientStructure"
].map(file => read(file)
    .replace(/^import .*$/gm, "")
    .replace(/^export default .*$/gm, "")
    .replace(/^export /gm, "")
    .replace(/const MAP_STRUCTURES = \[[\s\S]*?\] as const;/, "")
    .replace(/const TYPE_SORT_MAPPING: Record[\s\S]*?\n};/, "")
    .replace(/^const img_.*$|^img_.*$|^const lineHitboxPadding.*$/gm, "")
    .replaceAll("import.meta.url", '""'));
const median = read("utils").match(/const median = [\s\S]*?\n};/)[0];
const code = stripTypeScriptTypes([
    "class ClientStructure {}",
    "class SegmentLabelMapStructure { constructor(x,y) {this.x=x;this.y=y;} }",
    median, ...sources
].join("\n"), {mode:"transform"});
const api = Function(code + "\nreturn {simplify,preprocessMap,PROCESS_LAYERS,FourColorTheoremSolver,MapLayerManager,PathDrawer,StructureManager,LineClientStructure,RampClientStructure,RawMapLayerMaterial}")();

function layer(type, segmentId, x, y, w, h) {
    const axis = (min, n) => ({min,max:min+n-1,mid:min+(n-1)/2,avg:min+(n-1)/2});
    return {type,metaData:{segmentId,area:w*h*25}, pixels:[],
        compressedPixels:Array.from({length:h},(_,i)=>[x,y+i,w]).flat(),
        dimensions:{x:axis(x,w),y:axis(y,h),pixelCount:w*h}};
}
const map = {
    metaData:{version:2,nonce:"synthetic"}, pixelSize:5, size:{x:512,y:512},
    layers:[
        layer("wall",undefined,12,10,1,8),layer("segment","left",4,8,8,15),
        layer("segment","right",41,8,9,15),layer("floor",undefined,4,8,44,16),
        layer("segment","middle",12,8,28,16),layer("segment","north",16,2,16,6),
    ],
    entities:[
        {type:"predicted_path",points:[2,3,6,7,9,8,11,4]},
        {type:"path",points:[0,1,0.4,1,0.8,1,4,1,6,3,8,4,10,4,10,4]},
        {type:"path",points:[1,1,1,1,1,1]},
        {type:"path",points:[7,3,4,4,3,3,4,2,7,3]}
    ]
};
map.layers[1].dimensions.x.avg = 16; // trigger both medians
const {layers} = api.preprocessMap(structuredClone(map));
const solver = new api.FourColorTheoremSolver(layers,map.pixelSize);
const colors = layers.map(l=>solver.getColor(l.metaData.segmentId));
const labels = new api.StructureManager().buildMapStructuresFromLayerMapData(layers);
const digest = bytes => bytes.reduce((h,b)=>Math.imul(h^b,16777619)>>>0,2166136261);
const cases = [];
let hits;
for (const material of [...Object.values(api.RawMapLayerMaterial),"unknown"]) {
    layers.forEach(l=>l.metaData.material=material);
    for (const mode of ["light","dark"]) {
        for (const selected of [[],["middle"],["right","north"]]) {
            const r = api.PROCESS_LAYERS(layers,map.pixelSize,mode,selected);
            cases.push([material,mode,selected,digest(r.pixelData),digest(r.segmentLookupData)]);
            const info = {...r,data:r.segmentLookupData,idMapping:r.segmentLookupIdMapping};
            hits ??= [[4,8],[3.9,8],[12,10],[11.5,10],[11.49,10],[50,8],[50.01,8],[20,2],[6,24],[40,16]].map(
                ([x,y])=>[x,y,api.MapLayerManager.prototype.getIntersectingSegment.call({segmentLookupInfo:info},x,y)]);
        }
    }
}
const paths = ["light","dark"].map(paletteMode=>decodeURIComponent(api.PathDrawer.createSVGDataUrlFromPaths({
    pathMapEntities:map.entities,mapWidth:512,mapHeight:512,pixelSize:5,paletteMode
}).split(",")[1]));
function snap(cls,input) {
    const obj = Object.create(cls.prototype);
    const keys = input.map((_,i)=>(i%2?"y":"x")+Math.floor(i/2));
    keys.forEach((k,i)=>obj[k]=input[i]);
    obj.postProcess();
    return [input,keys.map(k=>obj[k])];
}
const lines = [[1,1,1,1],[3.2,5,3,4.9],[0,0,-5,13],[-0.5,1.7,10,9]].map(v=>snap(api.LineClientStructure,v));
const ramps = [[1,1,6,3,3,9,-2,7],[1,2,4,2,4,9,1,9]].map(v=>snap(api.RampClientStructure,v));

// Run the fit and wheel math from BaseMap with an axis-aligned recording context.
const base = readFileSync(new URL("../../../frontend/src/map/BaseMap.tsx", import.meta.url), "utf8");
const between = (start,end) => base.slice(base.indexOf(start),base.indexOf(end,base.indexOf(start)));
const viewportCode = stripTypeScriptTypes([
    read("map/utils/helpers").replace(/^import .*$/gm,"").replace(/^export /gm,""),
    between("const SCROLL_PARAMETERS", "abstract class BaseMap").split("};")[0]+"};",
    "class Viewport { fit(){",
    between("const boundingBox = {","this.updateInternalDrawableState();"),
    "} wheel(evt){",
    between("const scaledPixels = evt.deltaY","this.updateScaleFactor();"),
    "} }"
].join("\n"),{mode:"transform"});

const viewports=[];
for (const ratio of [null,1,1.5,2,3]) {
    const navigator = {vendor:ratio===null ? "Apple Computer, Inc." : "",userAgent:""};
    const {Viewport,considerHiDPI} = Function("window","navigator",viewportCode+
        "; return {Viewport,considerHiDPI};")({devicePixelRatio:ratio,navigator},navigator);
    let tx=0,ty=0,scale=1;
    const ctxWrapper={
        translate(x,y){tx+=scale*x;ty+=scale*y;},
        scale(x,y){if(x!==y)throw Error("nonuniform");scale*=x;},
        getScaleFactor(){return {scaleX:scale};},
        mapPointToCurrentTransform(x,y){return {x:(x-tx)/scale,y:(y-ty)/scale};}
    };
    const view=Object.assign(new Viewport(),{props:{rawMap:map},ctxWrapper,
        canvas:{width:considerHiDPI(450),height:considerHiDPI(270)}});
    view.fit();
    const frames=[[0,scale,tx,ty]];
    for(const deltaY of [-100,100,-390,399,10]){
        view.wheel({deltaY,offsetX:132.3,offsetY:78.5});
        frames.push([deltaY,scale,tx,ty]);
    }
    viewports.push({ratio,frames});
}
const manager=new api.StructureManager();
manager.setPixelSize(map.pixelSize);
const conversions=[[-10.1,-0.1],[0,1.1],[5,7.9],[11.25,100.5]].map(([x,y])=>[
    {x,y},manager.convertCMCoordinatesToPixelSpace({x,y}),manager.convertPixelCoordinatesToCMSpace({x,y})
]);

// One shared row per pair makes a complete visibility graph even with holes.
const rooms=["z","a","21","room 2","🟢"].map(id=>layer("segment",id,0,0,12,10));
let row=0;
for(let i=0;i<rooms.length;i++){
    for(let j=i+1;j<rooms.length;j++){
        rooms[i].pixels.push(0,row);
        rooms[j].pixels.push(11,row++);
    }
}
rooms.forEach(r=>delete r.compressedPixels);
const graphs=[30,15,10,5,2.5].map(pixelSize=>{
    const graph=new api.FourColorTheoremSolver(rooms,pixelSize);
    const colors=rooms.map(l=>graph.getColor(l.metaData.segmentId));
    const hashes=["light","dark"].map(mode=>digest(api.PROCESS_LAYERS(rooms,pixelSize,mode,[]).pixelData));
    return {pixelSize,colors,hashes};
});

// Repeated vertices, small steps, turns and ties in the distance pass.
const route = Array.from({length:96},(_,i)=>[
    (i%19)*0.375, ((i*i+3*i)%13)*0.25
]).flat();
const simplified=[];
for(const tolerance of [0,0.5,0.8,1,2,4,12]){
    for(const highest of [false,true]){
        simplified.push([tolerance,highest,api.simplify(route,tolerance,highest)]);
    }
}
const polygon=[{x:1,y:2},{x:9,y:5},{x:6,y:13},{x:-2,y:10}];
const crossings=[];
for(let y=0;y<=13;y++){
    for(let x=-3;x<=10;x++){
        crossings.push(api.RampClientStructure.prototype.isInsidePolygon({x,y},polygon));
    }
}
const reference={map,colors,labels,cases,hits,paths,lines,ramps,viewports,conversions,rooms,graphs,
    route,simplified,polygon,crossings};
const file=new URL("reference.json",import.meta.url);
const serialized=JSON.stringify(reference)+"\n";
if(process.argv.includes("--check")){
    if(readFileSync(file,"utf8")!==serialized)throw Error("Frontend reference results changed");
}else{
    writeFileSync(file,serialized);
}
