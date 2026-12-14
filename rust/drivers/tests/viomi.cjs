// Offline characterization of original vendor classes. No MiIO constructor or host probes.
const fs = require("node:fs");
const assert = require("node:assert/strict");
const root = "../../../backend/lib/";
require(root + "utils/misc").sleep = async () => {};
const models = require(root + "robots/viomi");
const Base = require(root + "core/ValetudoRobot");
Object.setPrototypeOf(require(root + "robots/viomi/ViomiValetudoRobot"), Base);
require(root + "utils/Tools").IS_LOWMEM_HOST = () => false;
require(root + "Logger").warn = () => {};
const clone = x => JSON.parse(JSON.stringify(x));
const results = {};
const A = { id: "11" }, B = { id: "13" };
const points = { pA: { x: 532, y: 615 }, pB: { x: 532, y: 771 }, pC: { x: 743, y: 771 }, pD: { x: 743, y: 615 } };
const zone = { points };
async function collect(name, C) {
    let events = [], wire = [], polls = 0;
    const r = new C({ config: { get: () => false }, valetudoEventStore: { raise: e => events.push(e.message ?? e.id) } });
    const embedded = new C({ config: { get: k => k === "embedded" } });
    const caps = r.capabilities;
    const output = results[name] = {
        identity: { implementation: name, manufacturer: r.getManufacturer(), modelName: r.getModelName(), modelDetails: r.getModelDetails() },
        initial: clone(r.state.attributes), caps: Object.keys(caps), embedded: Object.keys(embedded.capabilities),
        properties: Object.fromEntries(Object.entries(embedded.capabilities).map(([k, c]) => [k, c.getProperties()])),
        steps: []
    };
    r.pollMap = () => polls++;
    r.onMapUpdated(() => events.push("map"));
    r.onStateAttributesUpdated(() => events.push("attributes"));
    let propResponse;
    let mode = 0, remember = 1, edit = ["ok"], light = [1], voice = { curVoice: "de", targetVoice: "", progress: 0 };
    r.sendCommand = async(method, params = [], options = {}) => {
        let result = ["ok"];
        if (method === "get_prop") result = params.map(k => ({
            mode, remember_map: remember, run_state: 3, err_state: 0, battary_life: 71, box_type: 3,
            mop_type: 1, s_area: "12.37", s_time: "34", suction_grade: 2, water_grade: 13,
            is_mop: 1, has_map: 1, has_newmap: 0, light_state: light[0], v_state: 7, mop_route: 1
        })[k]);
        if (method === "get_prop" && propResponse !== undefined) result = propResponse;
        if (method === "set_remember") remember = params[0];
        if (method === "set_direction" && params[0] === 10) mode = mode === 5 ? 0 : 5;
        if (method === "get_notdisturb") result = [1, 22, 35, 7, 5];
        if (method === "get_consumables") result = [361, 2.875, 179.99, 180];
        if (method === "get_downloadstatus") result = voice;
        if (method === "arrange_room") result = edit;
        if (method === "miIO.info") result = { ap: { bssid: "ab", ssid: "offline", rssi: -42 }, netif: { localIp: "127.0.0.1" } };
        wire.push({ method, params, result, options });
        return result;
    };
    function save(step) {
        if (events.includes("attributes")) step.attributes = r.state.attributes;
        if (events.includes("map")) {
            const { nonce, ...metadata } = r.state.map.metaData;
            step.metadata = metadata;
        }
        output.steps.push(clone({ ...step, wire, events, polls }));
        events = []; wire = []; polls = 0;
    }
    function state(input) { r.parseAndUpdateState(input); save({ input }); }
    async function call(cap, method, ...args) {
        const key = cap + "Capability";
        const step = { key, method, args };
        try {
            step.value = await caps[key][method](...args);
            if (method === "getStatistics") step.value.forEach(p => delete p.timestamp);
            if (method === "getQuirks") step.value.sort((a, b) => a.id.localeCompare(b.id));
        } catch (e) {
            step.error = e.message;
            step.errorType = e.name;
        }
        save(step);
    }
    async function upload(file) {
        const data = fs.readFileSync(__dirname + "/../../../backend/test/lib/robots/3irobotix/res/map/" + file + ".bin");
        await r.parseMap(await r.preprocessMap(data));
        save({ file });
    }
    if (caps.CleanRouteControlCapability) {
        await call("CleanRouteControl", "getRoute");
        for (propResponse of [[0], [], [1, 2]]) await call("CleanRouteControl", "getRoute");
        propResponse = undefined;
        await call("CleanRouteControl", "setRoute", "deep");
        await call("CleanRouteControl", "setRoute", "normal");
    }
    if (caps.VoicePackManagementCapability) {
        const voiceCall = (...a) => call("VoicePackManagement", ...a);
        await voiceCall("getCurrentVoiceLanguage");
        for (const [targetVoice, progress] of [["", 0], ["it", 35], ["en", 0], ["zh", 12], ["de", 100]]) {
            voice = { curVoice: "de", targetVoice, progress };
            await voiceCall("getVoicePackOperationStatus");
        }
        await voiceCall("downloadVoicePack", { url: "http://127.0.0.1/test" });
        await voiceCall("downloadVoicePack", { language: "de", url: "http://127.0.0.1/pack", hash: "123" });
    }
    await r.pollState(); save({ poll: true });
    await r.executeMapPoll(); save({ mapPoll: true });
    if (r.getModelName() !== "V6") {
        await call("BasicControl", "start");
        await call("WaterUsageControl", "selectPreset", "medium");
        await call("Quirks", "getQuirks");
        return;
    }
    const basic = m => call("BasicControl", m);
    for (const run_state of [0, 1, 2, 3, 4, 5, 6, 7, 9]) state({ run_state, battary_life: 100 });
    state({ run_state: 5, battary_life: 45 });
    state({ battary_life: null });
    await basic("home");
    for (const err_state of [500, 501, 502, 503, 507, 508, 509, 510, 511, 512, 513, 514, 515, 516, 521, 522, 525, 527, 528, 529, 530, 531, 537, 2101, 2102, 2103, 2104, 2105, 999]) state({ err_state });
    state({ run_state: 2, err_state: 2103 });
    state({ run_state: 3, mode: 5 }); state({ run_state: 1 }); state({ mode: 0 });
    state({ run_state: 5, mode: 0, err_state: 502, battary_life: 100 });
    for (const n of [0, 1, 2, 3, 8]) state({ run_state: 0, box_type: n, mop_type: n % 2, suction_grade: n, water_grade: n + 11, is_mop: n });
    for (const cap of ["FanSpeedControl", "WaterUsageControl", "OperationModeControl"]) {
        await call(cap, "getPresets");
        for (const p of [...caps[cap + "Capability"].getPresets(), "bad"]) await call(cap, "selectPreset", p);
    }
    await basic("pause"); await basic("start"); await basic("pause"); await basic("stop");
    state({ run_state: 3, is_mop: 2 }); await basic("pause");
    await call("MapSegmentation", "executeSegmentAction", [A, B], { iterations: 2 });
    state({ run_state: 3 }); await basic("pause"); state({ run_state: 2 }); await basic("start");
    state({ run_state: 4 }); await basic("pause"); await basic("start"); await basic("home");
    await call("Locate", "locate"); await call("SpeakerTest", "playTestSound");
    await call("SpeakerVolumeControl", "getVolume");
    propResponse = []; await call("SpeakerVolumeControl", "getVolume"); propResponse = undefined;
    for (const v of [0, 1, 25, 99]) await call("SpeakerVolumeControl", "setVolume", v);
    await call("WifiConfiguration", "getWifiStatus");
    const credentials = { type: "wpa2_psk", typeSpecificSettings: { password: "synthetic" } };
    await call("WifiConfiguration", "setWifiConfiguration", { ssid: "offline", credentials, metaData: {} });
    await call("WifiConfiguration", "setWifiConfiguration", { ssid: "invalid#", credentials, metaData: {} });
    await call("DoNotDisturb", "getDndConfiguration");
    await call("DoNotDisturb", "setDndConfiguration", { enabled: false, start: { hour: 23, minute: 45 }, end: { hour: 8, minute: 0 } });
    await call("CurrentStatistics", "getStatistics");
    await call("ConsumableMonitoring", "getConsumables");
    for (const pair of [["brush", "main"], ["brush", "side_right"], ["filter", "main"], ["mop", "main"], ["mop", "side_right"]])
        await call("ConsumableMonitoring", "resetConsumable", ...pair);
    for (const cap of ["CarpetModeControl", "PersistentMapControl"])
        for (const method of ["isEnabled", "disable", "isEnabled", "enable", "isEnabled"]) await call(cap, method);
    for (const m of ["manualControlActive", "enableManualControl", "enableManualControl", "manualControlActive"]) await call("ManualControl", m);
    for (const dir of ["forward", "backward", "rotate_clockwise", "rotate_counterclockwise", "bad"]) await call("ManualControl", "manualControl", dir);
    await call("ManualControl", "disableManualControl"); await call("ManualControl", "disableManualControl");
    for (const m of [0, 2, 5, 6]) { mode = m; await call("Quirks", "getQuirks"); }
    light = [4]; mode = 2; await call("Quirks", "getQuirks");
    state({ run_state: 0, mode: 2, is_mop: 0 }); await basic("start");
    for (const q of caps.QuirksCapability.quirks)
        for (const val of ["off", "on", "bad"]) await call("Quirks", "setQuirkValue", q.id, val);
    await call("Quirks", "setQuirkValue", "bad", "off");
    const zones = () => call("ZoneCleaning", "start", { zones: [zone, { points: { pA: points.pC, pC: points.pA } }], iterations: 2 });
    const restrict = () => call("CombinedVirtualRestrictions", "setVirtualRestrictions", { virtualWalls: [zone], restrictedZones: [zone] });
    const join = () => call("MapSegmentEdit", "joinSegments", A, B);
    const split = () => call("MapSegmentEdit", "splitSegment", A, points.pA, points.pC);
    const rename = () => call("MapSegmentRename", "renameSegment", B, "Hall");
    async function readMap() {
        await call("MapSegmentation", "getSegments");
        await call("CombinedVirtualRestrictions", "getVirtualRestrictions");
    }
    await readMap();
    await zones(); await restrict(); await join(); await split(); await rename();
    await upload("viomi_v6_41_no_uniquemapid");
    await upload("converted_3290_no_id"); await upload("converted_3290_noid_segments");
    await upload("viomi_v6_41_no_path"); await upload("converted_3290_no_id");
    await upload("converted_3790"); await readMap();
    await upload("viomi_v6_41_virtual_restrictions_and_active_zones"); await readMap();
    await upload("viomi_v7_47_cleaned_segment_ids"); await readMap();
    await call("MapSegmentEdit", "splitSegment", A, { x: 1100.5, y: 450.5 }, { x: 510.5, y: 501.5 });
    await call("CombinedVirtualRestrictions", "setVirtualRestrictions", { virtualWalls: [], restrictedZones: [] });
    await zones(); state({ run_state: 3 }); await basic("pause"); state({ run_state: 2 }); await basic("start"); await basic("stop");
    await restrict(); await join(); await split(); await rename();
    edit = ["fail"]; await join(); await split();
    await call("MapReset", "reset"); await readMap();
    await upload("converted_3290_no_id"); await readMap();
    await rename();
    state({ run_state: 1, is_mop: 0, mode: 2 });
    await call("MapSegmentation", "executeSegmentAction", [{ id: "14" }], { iterations: 1 });
    state({ run_state: 3 }); state({ run_state: 4 }); await basic("start");
    state({ run_state: 1, mode: 0, is_mop: 0 }); await basic("start");
    state({ run_state: 2, mode: 0, is_mop: 1 }); await basic("start");
    state({ run_state: 3, err_state: "502" }); state({ err_state: 2103 });
    state({ s_area: "13m", s_time: "7.30" });
    propResponse = [5, 0, 0, 100]; await call("CurrentStatistics", "getStatistics");
    propResponse = undefined;
    const overrides = { fanSpeeds: { low: 7, custom: 8 }, waterGrades: { high: 22, custom: 21 } };
    const custom = new C({ config: { get: () => false }, ...overrides });
    custom.sendCommand = r.sendCommand;
    const input = { suction_grade: 8, water_grade: 21 };
    custom.parseAndUpdateState(input);
    const presets = [];
    for (const key of ["FanSpeedControlCapability", "WaterUsageControlCapability"]) {
        const cap = custom.capabilities[key];
        presets.push({ key, names: cap.getPresets() });
        await cap.selectPreset("custom");
    }
    output.custom = { overrides, input, presets, wire, attributes: custom.state.attributes };
}
(async() => {
    for (const [name, C] of Object.entries(models)) await collect(name, C);
    const file = __dirname + "/viomi.json";
    if (process.argv.includes("--check")) assert.deepEqual(JSON.parse(fs.readFileSync(file)), clone(results));
    else fs.writeFileSync(file, JSON.stringify(results).replace(/},\{"(key|input|file|poll|mapPoll)":/g, '},\n{"$1":') + "\n");
})().catch(e => { console.error(e);process.exitCode = 1; });
