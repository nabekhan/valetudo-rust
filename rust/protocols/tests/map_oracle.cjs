// Exercise original JS parsers directly, without connecting a robot.
const {readFileSync, readdirSync} = require("node:fs");
const {deflateSync, gzipSync} = require("node:zlib");
const {join} = require("node:path");
const Logger = require("../../../backend/lib/Logger");
Logger.warn = Logger.error = Logger.debug = () => {};
const RR = require("../../../backend/lib/robots/roborock/RoborockMapParser");
const Dreame = require("../../../backend/lib/robots/dreame/DreameMapParser");
const Viomi = require("../../../backend/lib/robots/3irobotix/ThreeIRobotixMapParser");
const Midea = require("../../../backend/lib/robots/midea/MideaMapParser");
const {encodeSemanticMapInfo} = require("../../../backend/lib/robots/midea/generated/midea_protobufs");

function emit(entry) {
    if (entry.map) delete entry.map.metaData.nonce;
    console.log(JSON.stringify(entry, (_, v) => ArrayBuffer.isView(v) ? Array.from(v) : v));
}

async function binaries() {
    const raw = new Set(["1c_map_01.bin", "d9_1058_no_segments.bin", "d9_1058_with_segments.bin"]);
    for (const [vendor, parser] of [["roborock", RR], ["dreame", Dreame], ["3irobotix", Viomi]]) {
        const folder = join(__dirname, "../../../backend/test/lib/robots", vendor, "res/map");
        for (const file of readdirSync(folder).filter(f => f.endsWith(".bin")).sort()) {
            const data = readFileSync(join(folder, file));
            const samples = file === "d9_1093_multi_map.bin"
                ? JSON.parse(data).mapstr.map(x => Buffer.from(x.map)) : [data];
            for (const sample of samples) {
                const bytes = parser === RR ? gzipSync(sample) : sample;
                const frame = raw.has(file) ? bytes : await parser.PREPROCESS(bytes);
                emit({vendor, file, bytes: bytes.toString("base64"), map: await parser.PARSE(frame)});
            }
        }
    }
}

async function failures() {
    const DreameRobot = require("../../../backend/lib/robots/dreame/DreameValetudoRobot");
    const fixture = path => readFileSync(join(__dirname, "../../../backend/test/lib/robots", path));
    for (const [vendor, parser, raw] of [
        ["roborock", RR, fixture("roborock/res/map/S5_FW1886_with_goto_target.bin")],
        ["dreame", Dreame, fixture("dreame/res/map/d9_1058_with_segments.bin")],
        ["3irobotix", Viomi, await Viomi.PREPROCESS(fixture("3irobotix/res/map/converted_3790.bin"))]
    ]) {
        const compress = parser === RR ? gzipSync : deflateSync;
        const original = compress(raw);
        const corrupt = Buffer.from(original);
        corrupt[corrupt.length - 2] ^= 0x40;
        const cases = [
            ["partial trailer", original.subarray(0,-1)],
            ["no trailer", original.subarray(0,-4)],
            ["bad checksum", corrupt],
            ["interrupted", original.subarray(0, Math.floor(original.length/2))],
            ...[0,1,2,3,4,7,8,12,18].map(n => ["header " + n, compress(raw.subarray(0,n))])
        ];
        for (const [file, compressed] of cases) {
            const bytes = parser === Dreame ? Buffer.from(compressed.toString("base64url")) : compressed;
            let failed = false, map;
            try {
                const frame = parser === Dreame
                    ? await DreameRobot.prototype.preprocessMap(bytes)
                    : await parser.PREPROCESS(bytes);
                map = await parser.PARSE(frame);
            } catch { failed = true; }
            emit({vendor, file, bytes: bytes.toString("base64"), failed, map});
        }
    }
}

async function incremental() {
    const rooms = {1: {material: "2", name: "浴室"}, 2: {material: 3, name: "未命名"}};
    const provider = {getRoomMetadata: () => rooms, isDocked: false};
    const parser = new Midea({mapHacksProvider: provider});
    const encode = bytes => deflateSync(Buffer.from(bytes)).toString("base64");
    const image = encode([170, 1, 2, 98, 99, 100, 109, 251, 255]);
    const track = encode([0,11,0,21,0,100, 0,10,0,22,0,100]);
    const carpet = encode([2,1,3,0,0,0,0,0,0,10,0,21,0,11,0,20]);
    const obstacles = encode(encodeSemanticMapInfo({objects:[
        {object_type: 7, center_point: {x:10, y:20}, ai_image_info:{confidence:91}},
        {object_type: 21, center_point: {x:11, y:21}},
        {object_type: 543, center_point: {x:12, y:20}}
    ]}));
    const zone = {pA:{x:12,y:20}, pC:{x:10,y:21}};
    const steps = [
        ["evt_active_segments", {segmentIds:[1, "98"]}],
        ["map", "info_map 2 10 20 12 22 " + image],
        ["map", "info_map invalid 0 0 2 2 " + image],
        ["map", "info_map 1 1 2 3 4 " + encode([0,1,2])],
        ["virtual", "line 10 20 11 21 11 21 12 22 1"],
        ["forbidden", "forbid_zone 12 20 10 22 1"],
        ["mop_forbidden", "forbid_zone 10 22 12 21 0"],
        ["virtual", "line 10 20 11 21"],
        ["forbidden", "forbid_zone 10 20 1"],
        ["mop_forbidden", ""],
        ["evt_active_zones", {zones:[zone]}],
        ["evt_active_zones", {zones:[zone, null]}],
        ["track", track],
        ["track", "YmFk"],
        ["track", encode([0,11,0,21,0,100,0])],
        ["track", track],
        ["dockPosition", {x:12,y:22,angle:270}],
        ["dockPosition", {x:0,y:0,angle:0}],
        ["track", ""],
        ["user_defined_carpet", carpet],
        ["user_defined_carpet", encode([2,2,1])],
        ["user_defined_carpet", carpet],
        ["user_defined_carpet", "YmFk"],
        ["semantic_data", obstacles],
        ["semantic_data", encode([0xff])],
        ["semantic_data", obstacles],
        ["semantic_data", "YmFk"],
        ["map", "info_map 2 10 20 12 22 " + encode([170,1,2])],
        ["map", "info_map 2 10 20 10 20 " + image],
        ["map", "info_map 2 10 20 12 22 YmFk"],
        ["map", "info_map 2 10 20 12 22 " + image],
    ];
    for (const [kind, data] of steps) {
        let failed = false;
        try { await parser.update(kind, data); } catch { failed = true; }
        emit({kind, data, rooms, failed, map: parser.getCurrentMap()});
    }
}

({binary:binaries, incremental, failures})[process.argv[2]]().catch(e => {
    console.error(e);
    process.exitCode = 1;
});
