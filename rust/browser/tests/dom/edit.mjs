// Exercise the actual release Wasm through the shell's delegated events.
// The fixture uses a 10x viewport translated by (-60,-70), 5 cm/map pixel.
import {find,click,fill,waitFor,route} from "./environment.mjs";
import {compare,preprocess} from "./map-reference.mjs";
import {request} from "./controls-reference.mjs";
import {setTimeout as sleep} from "node:timers/promises";
import assert from "node:assert/strict";

const selector=name=>'[data-action="edit-'+name+'"]';
const control=name=>find(selector(name));
const press=name=>click(selector(name));
const close=()=>click('[data-action="cancel"]');
const pt=(x,y)=>({x,y});
const box=(x,y,w,h)=>({pA:pt(x,y),pB:pt(x+w,y),pC:pt(x+w,y+h),pD:pt(x,y+h)});

export async function checkEdits({raw,canvas,frames,mouse,touch,navigateMap,publish,status,edits,response,pixel}){
    const tap=(x,y)=>{mouse("mousedown",x,y);mouse("mouseup",x,y)};
    const drag=(x,y,a,b)=>{
        mouse("mousedown",x,y);
        mouse("mousemove",x+7,y);
        mouse("mousemove",a,b);
        mouse("mouseup",a,b);
    };
    const compareFrame=async options=>{
        await frames();
        await compare(raw,canvas(),options);
    };
    const mode=async key=>{
        await press("modes");
        await click('[data-mode="'+key+'"]');
        assert.equal(window.localStorage.getItem("live-map-mode"),key);
        await waitFor(()=>control("run"));
    };
    let comparisons=0;
    async function expectPut(cap,body){
        await waitFor(()=>edits.length);
        const received=edits.shift();
        assert.deepEqual(received,{cap:cap+"Capability",body});
        const method={
            MapSegmentation:"sendCleanSegmentsCommand",ZoneCleaning:"sendCleanZonesCommand",
            GoToLocation:"sendGoToCommand",MapSegmentEdit:body.action==="join_segments"?"sendJoinSegmentsCommand":"sendSplitSegmentCommand",
            MapSegmentRename:"sendRenameSegmentCommand",MapSegmentMaterialControl:"sendSetSegmentMaterialCommand",
            CombinedVirtualRestrictions:"sendCombinedVirtualRestrictionsUpdate",MapAnnotations:"sendMapAnnotationsUpdate",
            MapReset:"sendMapReset",MappingPass:"sendStartMappingPass",PersistentMapControl:"sendPersistentMapEnabled",
        }[cap];
        const arg=cap==="GoToLocation"?body.coordinates:cap==="PersistentMapControl"?body.action==="enable":body;
        const oracle=await request(method,arg);
        assert.deepEqual(["/robot/capabilities/"+received.cap,received.body],oracle);
        comparisons++;
        await waitFor(()=>!find("#map-panel .spinner"));
    }
    async function preview(body){
        const run=control("run");
        const dispatch=type=>run.dispatchEvent(new window.PointerEvent(type,{bubbles:true,button:0}));
        dispatch("pointerdown");
        await waitFor(()=>find("#modal").open&&find("#map-payload"));
        dispatch("pointerup");
        run.click();
        assert.deepEqual(JSON.parse(find("#map-payload").textContent),body);
        await close();
        assert.deepEqual(edits,[]);
    }
    async function home(){
        await route("/");
        await waitFor(()=>control("run")&&pixel(680,530)[0]>150);
    }

    await home();
    assert.equal(control("modes").textContent,"Segments");
    assert.ok(control("run").disabled);
    tap(350,65);tap(75,65);
    await waitFor(()=>pixel(830,590)[2]===153);
    await compareFrame({selected:["2","1"]});
    await press("iterations");
    const rooms={action:"start_segment_action",segment_ids:["2","1"],iterations:2,customOrder:true};
    await preview(rooms);
    status("cleaning");
    await waitFor(()=>control("run").disabled);
    status("paused");
    await press("run");
    await expectPut("MapSegmentation",rooms);
    await waitFor(()=>pixel(830,590)[2]===255);
    assert.equal(control("clear"),null);
    assert.equal(control("iterations").textContent,"2×");
    status("docked");
    tap(75,65);
    await mode("zones");
    await waitFor(()=>pixel(830,590)[2]===255);
    assert.equal(control("iterations").textContent,"1×");
    await press("zone");
    await compareFrame({drafts:[["Zone",35,25,65,55,true]]});
    await click('[data-action="start"]');
    assert.match(find("#modal h2").textContent,/full cleanup/);
    await close();
    drag(440,330,490,350);
    await compareFrame({drafts:[["Zone",40,27,70,57,true]]});
    touch("touchstart",[4,640,500]);
    touch("touchmove",[4,650,510]);
    touch("touchmove",[4,682,529]);
    touch("touchend",[4,682,529]);
    await compareFrame({drafts:[["Zone",40,27,74,60,true]]});
    tap(20,20);
    await compareFrame({drafts:[["Zone",40,27,74,60,false]]});
    await press("zone");
    assert.ok(control("zone").disabled);
    await press("iterations");
    const zones={action:"clean",iterations:2,zones:[
        {points:box(200,135,170,165)},{points:box(175,125,150,150)}
    ]};
    await preview(zones);
    response.status=400;
    await press("run");
    await expectPut("ZoneCleaning",zones);
    assert.match(find("#snacks").textContent,/Map command rejected/);
    assert.ok(!control("run").disabled);
    response.status=200;
    tap(290,180);
    assert.ok(!control("zone").disabled);
    await press("run");
    await expectPut("ZoneCleaning",{...zones,zones:zones.zones.slice(0,1)});
    assert.equal(control("clear"),null);
    await press("zone");
    await mode("goto");
    assert.ok(control("run").disabled);
    tap(340,330);
    tap(421,354);
    await compareFrame({drafts:[["GoToTarget",48.1,42.4]]});
    const go={action:"goto",coordinates:pt(240,212)};
    await preview(go);
    await click('[data-action="start"]');
    assert.match(find("#modal h2").textContent,/full cleanup/);
    await close();
    response.status=204;
    await press("run");
    await expectPut("GoToLocation",go);
    response.status=200;
    assert.ok(control("run").disabled);
    tap(440,330);
    await press("clear");
    assert.ok(control("run").disabled);

    await navigateMap("segments");
    await waitFor(()=>pixel(780,530)[0]>0);
    await press("help");
    assert.match(find("#modal h2").textContent,/Segment Management/);
    assert.match(find("#modal section").textContent,/Can I delete a segment/);
    await close();
    status("idle");
    await waitFor(()=>find("#map-panel").textContent.includes("docked"));
    tap(75,65);
    assert.equal(control("cut"),null);
    status("docked");
    await waitFor(()=>find("#map-panel").textContent.includes("select a segment"));
    tap(350,65);
    await press("material");
    assert.equal(find("input[name=material]:checked").value,"wood_vertical");
    find("input[value=tile]").click();
    response.status=204;
    await press("material-submit");
    await expectPut("MapSegmentMaterialControl",{action:"set_material",segment_id:"2",material:"tile"});
    assert.match(find("#snacks").textContent,/Could not set segment material/);
    assert.ok(control("material"));
    response.status=200;
    await press("material");
    find("input[value=tile]").click();
    await press("material-submit");
    await expectPut("MapSegmentMaterialControl",{action:"set_material",segment_id:"2",material:"tile"});
    tap(75,65);
    await press("rename");
    assert.equal(find("#segment-name").value,"Kitchen");
    fill("segment-name","  Loft & den  ");
    find("#segment-name").dispatchEvent(new window.KeyboardEvent("keydown",{key:"Enter",bubbles:true}));
    await expectPut("MapSegmentRename",{action:"rename_segment",segment_id:"1",name:"Loft & den"});
    tap(350,65);tap(75,65);
    assert.equal(control("cut"),null);
    assert.equal(control("join").textContent,"Join Hall and Kitchen");
    await press("join");
    await expectPut("MapSegmentEdit",{action:"join_segments",segment_a_id:"2",segment_b_id:"1"});
    tap(75,65);
    await press("cut");
    await waitFor(()=>pixel(830,590)[2]===153);
    await compareFrame({editor:"segments",selected:["1"],drafts:[["CuttingLine",35,25,65,55,true]]});
    tap(350,65);
    assert.ok(control("split"));
    assert.equal(control("join"),null);
    tap(440,330);
    drag(590,480,690,180);
    await compareFrame({editor:"segments",selected:["1"],drafts:[["CuttingLine",35,25,75,25,true]]});
    await press("split");
    await expectPut("MapSegmentEdit",{action:"split_segment",segment_id:"1",pA:pt(175,125),pB:pt(375,125)});
    await waitFor(()=>pixel(830,590)[2]===255);

    await navigateMap("virtual_restrictions");
    await waitFor(()=>pixel(780,530)[0]>0);
    await press("help");
    assert.match(find("#modal section").textContent,/preventing a disaster/s);
    await close();
    await press("add");
    assert.ok(control("wall"));
    document.dispatchEvent(new window.KeyboardEvent("keydown",{key:"Escape",bubbles:true}));
    assert.equal(control("wall"),null);
    await press("add");
    await press("dismiss");
    assert.equal(control("wall"),null);
    tap(730,90);
    await compareFrame({editor:"restrictions",active:["no_go_area"]});
    tap(735,230);
    await compareFrame({editor:"restrictions",active:["no_mop_area"]});
    tap(130,385);
    await compareFrame({editor:"restrictions",taps:[[730,90],[735,230],[130,385]]});
    tap(20,20);
    tap(130,385);
    await compareFrame({editor:"restrictions",active:["virtual_wall"]});
    tap(70,380);
    tap(730,90);
    await press("add");
    assert.equal(control("wall").textContent,"Wall (0)");
    await press("wall");
    await press("clear");
    assert.ok(control("clear").disabled);
    await press("refresh");
    await compareFrame({editor:"restrictions"});
    await press("clear");
    async function add(name){await press("add");await press(name)}
    await add("no-mop");
    drag(440,330,620,350);
    await add("no-go");
    await add("wall");
    const restrictions={virtualWalls:[{points:{pA:pt(175,125),pB:pt(325,275)}}],
        restrictedZones:[{type:"regular",points:box(175,125,150,150)},{type:"mop",points:box(265,135,150,150)}]};
    await press("save");
    await expectPut("CombinedVirtualRestrictions",restrictions);
    await waitFor(()=>find("#snacks").textContent.includes("Saved successfully"));
    publish({...raw,metaData:{version:2,nonce:"saved"},entities:raw.entities.filter(e=>!["no_go_area","no_mop_area","virtual_wall"].includes(e.type))});
    await waitFor(()=>control("clear").disabled);
    publish(raw);
    await sleep(100);
    assert.ok(control("clear").disabled);
    await press("refresh");
    await compareFrame({editor:"restrictions"});
    await navigateMap("annotations");
    await waitFor(()=>pixel(780,530)[0]>0);
    await press("help");
    assert.match(find("#modal section").textContent,/Thresholds.*Ramps.*Curtains/s);
    await close();
    tap(650,330);
    await compareFrame({editor:"annotations",active:["curtain"]});
    tap(650,400);
    await compareFrame({editor:"annotations",active:["threshold"]});
    tap(365,530);
    await compareFrame({editor:"annotations",taps:[[650,330],[650,400],[365,530]]});
    tap(20,20);
    tap(365,530);
    await compareFrame({editor:"annotations",active:["ramp"]});
    await press("clear");
    await add("ramp");
    drag(490,280,490,380);
    await add("curtain");
    await add("threshold");
    await press("save");
    await expectPut("MapAnnotations",[
        {type:"threshold",points:[pt(200,150),pt(300,250)]},
        {type:"curtain",points:[pt(200,150),pt(300,250)]},
        {type:"ramp",points:[pt(275,175),pt(275,225),pt(225,225),pt(225,175)]},
    ]);
    await press("clear");
    await press("save");
    await expectPut("MapAnnotations",[]);
    await route("/options/map_management");
    await waitFor(()=>find("#map-persistent")?.checked);
    for(const page of ["segments","virtual_restrictions","annotations","robot_coverage","spectator"]){
        assert.ok(find('#page a[href="#/options/map_management/'+page+'"]'),page);
    }
    await click('[data-action="map-info"]');
    assert.match(find("#modal h2").textContent,/Map Management/);
    assert.match(find("#modal section").textContent,/Terminology.*Segments.*Zones/s);
    await close();
    await click('[data-action="map-utilities"]');
    assert.match(find("#modal section").textContent,/map data provided by the robot/);
    await close();
    await click("#map-persistent");
    assert.match(find("#modal section").textContent,/delete/);
    await close();
    assert.ok(find("#map-persistent").checked);
    await click("#map-persistent");
    await click('[data-action="disable-persistent"]');
    await expectPut("PersistentMapControl",{action:"disable"});
    await waitFor(()=>!find("#map-persistent").checked);
    await click("#map-persistent");
    await expectPut("PersistentMapControl",{action:"enable"});
    for(const [action,confirm,cap,command] of [
        ["mapping","start-mapping","MappingPass","start_mapping"],["reset","reset-confirm","MapReset","reset"]
    ]){
        await click('#page [data-action="'+action+'"]');
        await close();
        assert.deepEqual(edits,[]);
        await click('#page [data-action="'+action+'"]');
        await click('[data-action="'+confirm+'"]');
        await expectPut(cap,{action:command});
    }
    // Capture only the browser download boundary, then inspect the real Blob URL.
    globalThis.HTMLAnchorElement=window.HTMLAnchorElement;
    const previous=window.HTMLAnchorElement.prototype.click;
    let download;
    window.HTMLAnchorElement.prototype.click=function(){download={href:this.href,name:this.download}};
    try{
        await click("#map-export");
        assert.match(download.name,/^ValetudoMapExport-synthetic-\d{4}-\d\d-\d\dT\d\d-\d\d-\d\d\.json$/);
        assert.match(download.href,/^blob:/);
        const result=await fetch(download.href);
        assert.equal(result.headers.get("content-type"),"application/json");
        assert.deepEqual(await result.json(),preprocess(raw));
    }finally{window.HTMLAnchorElement.prototype.click=previous}
    await home();
    assert.equal(control("modes").textContent,"Go To");
    assert.ok(control("run").disabled);
    tap(440,330);
    response.delay=260;
    await press("run");
    assert.ok(control("run").disabled);
    await mode("zones");
    await press("zone");
    await sleep(310);
    response.delay=0;
    await expectPut("GoToLocation",{action:"goto",coordinates:pt(250,200)});
    assert.ok(!control("run").disabled);
    await mode("segments");
    assert.ok(control("run").disabled);
    assert.deepEqual(edits,[]);
    console.log(comparisons,"map requests matched original client, download matched preprocessMap");
}
