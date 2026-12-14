// Test-only oracle. Render the checkout's React controls against the same
// query snapshots and record the original axios calls without network access.
import {createRequire} from "node:module";
import {readFileSync} from "node:fs";
import {dirname,resolve} from "node:path";
import {fileURLToPath} from "node:url";

const src=process.env.VALETUDO_ORIGINAL
    ? resolve(process.env.VALETUDO_ORIGINAL,"frontend/src")
    : fileURLToPath(new URL("../../../../frontend/src/",import.meta.url));
const require=createRequire(resolve(src,"../package.json"));
const React=require("react");
const {renderToStaticMarkup}=require("react-dom/server");
const ts=require("typescript");
const modules=new Map();
const bindings=new Map();
function load(file){
    if(bindings.has(file))return bindings.get(file);
    if(modules.has(file))return modules.get(file);
    const exports={};
    modules.set(file,exports);
    let source,fileName;
    for(const ext of [".ts",".tsx"]){
        try {fileName=file+ext;source=readFileSync(file+ext,"utf8");break}
        catch(e){if(e.code!=="ENOENT")throw e}
    }
    if(!source)throw Error("Unknown original module "+file);
    const {outputText}=ts.transpileModule(source,{fileName,compilerOptions:{
        module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2020,
        jsx:ts.JsxEmit.React,esModuleInterop:true
    }});
    const local=name=>name.startsWith(".")?load(resolve(dirname(file),name)):require(name);
    new Function("require","exports",outputText)(local,exports);
    return exports;
}
const original=name=>load(resolve(src,name));
const bind=(name,values)=>bindings.set(resolve(src,name),values);
const {Capability}=original("api/types");
const {RobotAttributeClass}=original("api/RawRobotState");
const requests=[];
const client=original("api/client");
client.valetudoAPI.defaults.adapter=async config=>{
    requests.push([config.url,JSON.parse(config.data)]);
    return {status:200,headers:{},data:"",config};
};
export async function request(method,...args){
    await client[method](...args);
    return requests.shift();
}

export function reference(data){
    const capabilities=data["/robot/capabilities"];
    const attributes=()=>data["/robot/state/attributes"];
    const useMutation=()=>({isPending:false});
    bind("api",{
        Capability,RobotAttributeClass,
        useRobotInformationQuery:()=>({data:data["/robot"]}),
        useRobotStatusQuery:()=>({data:attributes().find(a=>a.__class===RobotAttributeClass.StatusState)}),
        useRobotAttributeQuery:(type,select=a=>a)=>({data:select(attributes().filter(a=>a.__class===type))}),
        useBasicControlMutation:useMutation,useAutoEmptyDockManualTriggerMutation:useMutation,
        useMopDockCleanManualTriggerMutation:useMutation,useMopDockDryManualTriggerMutation:useMutation,
        usePresetSelectionsQuery:cap=>({data:data["/robot/capabilities/"+cap+"/presets"]}),
        usePresetSelectionMutation:useMutation,
        capabilityToPresetType:{
            [Capability.FanSpeedControl]:"fan_speed",
            [Capability.OperationModeControl]:"operation_mode",
            [Capability.WaterUsageControl]:"water_grade"
        },
        useCurrentStatisticsQuery:()=>({data:data["/robot/capabilities/CurrentStatisticsCapability"]})
    });
    bind("map/BaseMap",{usePendingMapAction:()=>({hasPendingMapAction:false})});
    bind("CapabilitiesProvider",{useCapabilitiesSupported:(...caps)=>caps.map(c=>capabilities.includes(c))});
    const Controls=original("controls/ControlsBody").default;
    return ()=>{
        const root=document.createElement("div");
        root.innerHTML=renderToStaticMarkup(React.createElement(Controls));
        root.querySelectorAll("style").forEach(e=>e.remove());
        return root;
    };
}

// Render the original options with fixture query results and record what
// the original components pass to the switch and select menu items.
export function deviceReference(data, switches, choices){
    const api={Capability,useLocateMutation:()=>({isPending:false})};
    const state=cap=>data["/robot/capabilities/"+cap+"Capability"];
    const caps=data["/robot/capabilities"];
    const items=[];
    for(const [cap,hook] of switches){
        api["use"+hook+"Query"]=()=>({data:state(cap)});
        api["use"+hook+"Mutation"]=()=>({isPending:false});
    }
    for(const [cap,hook,key] of choices){
        api["use"+hook+"Query"]=()=>({data:state(cap)[key]});
        api["use"+hook+"Mutation"]=()=>({isPending:false});
        const propertyHook=["CleanRoute","AutoEmptyDockAutoEmptyDuration","MopDockMopDryingTime"].includes(hook)?cap:hook;
        api["use"+propertyHook+"PropertiesQuery"]=()=>({data:structuredClone(data["/robot/capabilities/"+cap+"Capability/properties"])});
    }
    api.useConsumablePropertiesQuery=()=>({data:data["/robot/capabilities/ConsumableMonitoringCapability/properties"]});
    api.useConsumableStateQuery=()=>({data:state("ConsumableMonitoring")});
    api.useConsumableResetMutation=()=>({isPending:false});
    api.useTotalStatisticsQuery=()=>({data:structuredClone(state("TotalStatistics"))});
    bind("api",api);
    bind("CapabilitiesProvider",{useCapabilitiesSupported:(...names)=>names.map(n=>caps.includes(n))});
    bind("hooks",{useIsMobileView:()=>false});
    bind("components/PaperContainer.module.css",{});
    bind("components/HelpDialog.module.css",{});
    for(const name of ["SelectListMenuItem","ToggleSwitchListMenuItem"]){
        const component=original("components/list_menu/"+name);
        const Item=component[name];
        component[name]=props=>{
            items.push(props);
            return React.createElement(Item,props);
        };
    }
    const {MemoryRouter}=require("react-router-dom");
    const render=name=>{
        const root=document.createElement("div");
        root.innerHTML=renderToStaticMarkup(React.createElement(MemoryRouter,null,React.createElement(original("robot/"+name).default)));
        root.querySelectorAll("style").forEach(el=>el.remove());
        return root;
    };
    const menu=render("RobotOptions");
    return {menu,items,consumables:render("Consumables"),statistics:render("TotalStatistics"),
        achievements:original("robot/res/StatisticsAchievements").statisticsAchievements,
        statValue:original("utils").getHumanReadableStatValue};
}

// Load only the checkout's components and client in this test process.
// Hook reads use the same snapshots sent to the Wasm over loopback.
export function scheduleReference(data){
    const segmentPath="/robot/capabilities/MapSegmentationCapability";
    bind("api",{
        ...original("api/types"),
        useSegmentsQuery:()=>({data:data[segmentPath]}),
        useMapSegmentationPropertiesQuery:()=>({data:data[segmentPath+"/properties"]}),
        usePresetSelectionsQuery:cap=>({data:data["/robot/capabilities/"+cap+"/presets"]}),
    });
    const card=original("valetudo/timers/TimerCard");
    const actions=original("valetudo/timers/ActionControls");
    const {eventControls}=original("components/ValetudoEventControls");
    const preset=original("presetUtils");
    const {convertTimer}=original("valetudo/timers/TimerUtils");
    const render=(component,props)=>{
        const root=document.createElement("div");
        root.innerHTML=renderToStaticMarkup(React.createElement(component,props));
        root.querySelectorAll("style").forEach(node=>node.remove());
        return root;
    };
    return {
        convertTimer,
        Editor:original("valetudo/timers/TimerEditDialog").default,
        weekdays:card.weekdays,
        actionLabels:card.timerActionLabels,
        presets:values=>preset.sortPresets(values.filter(v=>v!=="custom")).map(value=>[value,preset.presetFriendlyNames[value]]),
        validate:action=>Boolean(actions.validateParams[action.type]?.(action.params)),
        card:timer=>render(card.default,{timer,timerProperties:data["/timers/properties"]}),
        segments:params=>render(actions.SegmentCleanupActionControls,{params,disabled:false}),
        event:event=>render(eventControls[event.__class]??eventControls.Default,{event}),
        async request(method,...args){
            let request;
            client.valetudoAPI.defaults.adapter=async config=>{
                request=[config.method.toUpperCase(),config.url,config.data===undefined?undefined:JSON.parse(config.data)];
                return {status:200,headers:{},data:"",config};
            };
            await client[method](...args);
            return request;
        }
    };
}

// Run the checkout's React admin pages in the test process only.
export function adminReference(data){
    const api={...original("api/types"),useLogLevelMutation:()=>({}),useUpdaterCommandMutation:()=>({})};
    const endpoints={
        RobotInformation:"/robot",RobotProperties:"/robot/properties",
        SystemHostInfo:"/system/host/info",SystemRuntimeInfo:"/system/runtime/info",
        ValetudoInformation:"/valetudo",ValetudoVersion:"/valetudo/version",
        UpdaterState:"/updater/state",ValetudoLog:"/valetudo/log/content",LogLevel:"/valetudo/log/level"
    };
    for(const [name,path] of Object.entries(endpoints)){
        api["use"+name+"Query"]=()=>({data:data[path]});
    }
    bind("api",api);
    bind("hooks",{useIsMobileView:()=>false});
    for(const path of ["components/PaperContainer","components/HelpDialog","components/RatioBar",
        "components/LogViewer","valetudo/Log","valetudo/Updater"]){
        bind(path+".module.css",{logline:"logline",content:"content",loglevel:"loglevel",timestamp:"timestamp"});
    }
    return {
        render(name){
            const root=document.createElement("div");
            root.innerHTML=renderToStaticMarkup(React.createElement(original("valetudo/"+name).default));
            root.querySelectorAll("style").forEach(el=>el.remove());
            return root;
        },
        async query(name){
            const previous=client.valetudoAPI.defaults.adapter;
            let path;
            client.valetudoAPI.defaults.adapter=async config=>{
                if(config.method!=="get")throw Error("Expected GET");
                path=config.url;
                return {status:200,headers:{},data:data[path],config};
            };
            try{await client[name]();return path;}
            finally{client.valetudoAPI.defaults.adapter=previous;}
        }
    };
}
