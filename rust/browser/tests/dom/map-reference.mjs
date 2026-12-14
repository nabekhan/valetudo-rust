// Test oracle only. Load the original TypeScript drawing classes in isolation
// on the same Skia backend used by the Wasm test. No application JS is served.
import {stripTypeScriptTypes} from "node:module";
import {readFileSync} from "node:fs";
import {createCanvas, ImageData, Image, DOMPoint, DOMMatrix} from "@napi-rs/canvas";
import assert from "node:assert/strict";

import {pathToFileURL} from "node:url";
const frontend = process.env.VALETUDO_ORIGINAL
    ? pathToFileURL(process.env.VALETUDO_ORIGINAL+"/frontend/src/")
    : new URL("../../../../frontend/src/",import.meta.url);
const source=file=>readFileSync(new URL(file,frontend),"utf8");
function ts(file){
    return source(file+".ts").replace(/^import .*$/gm,"")
        .replace(/^export default .*$/gm,"").replace(/^export /gm,"");
}

const names=["ActiveZone","Carpet","ChargerLocation","Curtain","GoToTarget","NoGoArea",
    "NoMopArea","Obstacle","Ramp","RobotPosition","SegmentLabel","Threshold","VirtualWall"];
const clients=["Zone","GoToTarget","Line","CuttingLine","RestrictedZone","NoGoArea","NoMopArea","VirtualWall","Threshold","Curtain","Ramp"];
function structure(name,client=false){
    const cls=name+(client?"Client":"Map")+"Structure";
    let code=source("map/structures/"+(client?"client":"map")+"_structures/"+cls+(name==="Obstacle"?".tsx":".ts"));
    // Only the obstacle's tap dialog uses JSX. Leave its draw routine intact.
    if(name==="Obstacle")code=code.slice(0,code.indexOf("    tap("))+"}";
    code=code.replace(/^import (\w+) from "\.\.\/icons\/(.*?\.svg)";/gm,(_,key,path)=>
        "const "+key+"="+JSON.stringify("data:image/svg+xml;charset=utf-8,"+encodeURIComponent(source("map/structures/icons/"+path)))+";")
        .replace(/^import .*$/gm,"").replace(/^export default .*$/gm,"");
    const images=Array.from(code.matchAll(/^const (\w+) = new Image\(\);/gm),m=>m[1]+".decode()");
    return "const "+cls+"=(()=>{\n"+code+"\n images.push("+images.join(",")+");return "+cls+";})();";
}
const code=[
    ...["api/RawMapData","api/mapUtils","colors","map/utils/colors/ColorUtils","map/utils/colors/MapAreaVertex",
        "map/utils/colors/MapAreaGraph","map/utils/colors/FourColorTheoremSolver","map/MapLayerManagerUtils",
        "map/utils/simplify_js","map/PathDrawer","map/utils/Canvas2DContextTrackingWrapper",
        "map/utils/helpers","map/structures/Structure","map/structures/map_structures/MapStructure"].map(ts),
    source("utils.ts").match(/const median = [\s\S]*?\n};/)[0],
    "const images=[];",...names.map(name=>structure(name)),
    ts("map/structures/client_structures/ClientStructure"),...clients.map(name=>structure(name,true)),ts("map/StructureManager").replaceAll("TYPE_SORT_MAPPING","STRUCTURE_ORDER")
].join("\n");
const load=Function("window","navigator","DOMMatrix","DOMPoint","Image","document",
    stripTypeScriptTypes(code,{mode:"transform"})+
    "\nreturn {images,preprocessMap,PROCESS_LAYERS,PathDrawer,StructureManager,Canvas2DContextTrackingWrapper,"+
    clients.map(name=>name+"ClientStructure").join(",")+"}");
let api;
export async function reference(raw,canvas,{scale=10,x=-60,y=-70,palette="light",selected=[],coverage=false,editor,drafts=[],active=[],taps=[]}={}){
    api??=load(window,window.navigator,DOMMatrix,DOMPoint,Image,{
        createElement(tag){assert.equal(tag,"canvas");return createCanvas(1,1)}
    });
    await Promise.all(api.images);
    const map=api.preprocessMap(structuredClone(raw));
    const {layers,pixelSize,entities,size}=map;
    const raster=api.PROCESS_LAYERS(layers,pixelSize,palette,selected);
    const layer=createCanvas(Math.round(size.x/pixelSize),Math.round(size.y/pixelSize));
    layer.getContext("2d").putImageData(new ImageData(new Uint8ClampedArray(raster.pixelData),
        raster.width,raster.height),raster.left,raster.top);
    const ctx=createCanvas(canvas.width,canvas.height).getContext("2d");
    const wrapper=new api.Canvas2DContextTrackingWrapper(ctx);
    wrapper.setTransform(scale,0,0,scale,x,y);
    const transform=wrapper.getTransform();
    ctx.imageSmoothingEnabled=false;
    ctx.drawImage(layer,0,0);
    for(const width of coverage?[5,0.5]:editor && editor!=="restrictions"?[]:[0.5]){
        const paths=entities.filter(e=>e.type==="path" || (!editor && width===0.5 && e.type==="predicted_path"));
        if(paths.length)ctx.drawImage(await api.PathDrawer.drawPaths({
            pathMapEntities:paths,mapWidth:size.x,mapHeight:size.y,pixelSize,paletteMode:palette,width,opacity:editor?0.5:1,
        }),0,0);
    }
    ctx.imageSmoothingEnabled=true;
    wrapper.setTransform(1,0,0,1,0,0);
    const manager=new api.StructureManager();
    manager.setPixelSize(pixelSize);
    manager.updateMapStructuresFromMapData(editor?{...map,entities:entities.filter(e=>["charger_location","carpet"].includes(e.type))}:map);
    for(const s of manager.getMapStructures()){
        if(s.type==="SegmentLabelMapStructure"){
            if(coverage||editor==="restrictions")continue;
            s.selected=selected.includes(s.id);
            if(s.selected && !editor)s.topLabel=["I","II"][selected.indexOf(s.id)];
        }
        s.draw(wrapper,transform,scale,pixelSize);
    }
    const kinds=editor==="restrictions"?{virtual_wall:"VirtualWall",no_go_area:"NoGoArea",no_mop_area:"NoMopArea"}:
        editor==="annotations"?{ramp:"Ramp",threshold:"Threshold",curtain:"Curtain"}:{};
    for(const {type,points} of entities){
        const cls=api[kinds[type]+"ClientStructure"];
        if(cls)manager.addClientStructure(new cls(...points.map(v=>Math.floor(v/pixelSize)),active.includes(type)));
    }
    if(taps.length){
        // LineClientStructure caches hit boxes in draw. Use a separate surface
        // to initialize them before replaying BaseMap's ordered tap interception.
        const scratch=new api.Canvas2DContextTrackingWrapper(createCanvas(canvas.width,canvas.height).getContext("2d"));
        for(const item of manager.getClientStructures())item.draw(scratch,transform,scale,pixelSize);
        for(const [x,y] of taps){
            manager.getClientStructures().some(item=>{
                const result=item.tap(new DOMPoint(x,y),transform,scale);
                if(result.deleteMe)manager.removeClientStructure(item);
                return result.stopPropagation;
            });
        }
    }
    for(const item of manager.getClientStructures())item.draw(wrapper,transform,scale,pixelSize);
    for(const [name,...args] of drafts){
        const cls=api[name+"ClientStructure"];
        new cls(...args).draw(wrapper,transform,scale,pixelSize);
    }
    return ctx.getImageData(0,0,canvas.width,canvas.height).data;
}

export function preprocess(raw){
    return api.preprocessMap(structuredClone(raw));
}

export let matches=0;
export async function compare(raw,canvas,options,prepared){
    const expected=prepared??await reference(raw,canvas,options);
    const actual=canvas.getContext("2d").getImageData(0,0,canvas.width,canvas.height).data;
    let differences=0,first=[],bins={};
    for(let i=0;i<actual.length;i+=4){
        if(actual[i]!==expected[i]||actual[i+1]!==expected[i+1]||actual[i+2]!==expected[i+2]||actual[i+3]!==expected[i+3]){
            differences++;
            const bin=Math.floor((i/4%canvas.width)/100)+","+Math.floor(i/4/canvas.width/100);bins[bin]=(bins[bin]||0)+1;
            if(first.length<4)first.push({x:i/4%canvas.width,y:Math.floor(i/4/canvas.width),
                actual:Array.from(actual.slice(i,i+4)),expected:Array.from(expected.slice(i,i+4))});
        }
    }
    assert.equal(differences,0,JSON.stringify({options,differences,first,bins}));
    matches++;
}
