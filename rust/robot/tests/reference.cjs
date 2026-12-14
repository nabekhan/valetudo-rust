// Run node tests/reference.cjs against the original checkout to refresh the GET and PUT test cases.
function save(file, value) {
    const data = JSON.stringify(value, null, 2) + '\n';
    if (process.argv.includes('--check')) {
        require('node:assert/strict').equal(require('node:fs').readFileSync(__dirname + '/' + file, 'utf8'), data);
    } else {
        require('node:fs').writeFileSync(__dirname + '/' + file, data);
    }
}
const Robot = require('../../../backend/lib/robots/mock/MockValetudoRobot');
const Router = require('../../../backend/lib/webserver/RobotRouter');
const EventStore = require('../../../backend/lib/ValetudoEventStore');
const robot = new Robot({ config: { get: () => false }, valetudoEventStore: new EventStore({}) });
const router = new Router({ robot, validator: (req, res, next) => next() });
const get = path => new Promise((resolve, reject) => router.getRouter()({ method: 'GET', url: path }, { json: resolve }, reject));
(async () => {
    const cases = {};
    for (const path of ['/', '/properties', '/state/attributes', '/capabilities'])
        cases[path] = await get(path);
    for (const cap of cases['/capabilities']) {
        for (const suffix of ['/properties', '', '/presets']) {
            if (cap === 'WifiScanCapability' && !suffix)
                continue;
            const path = '/capabilities/' + cap + suffix;
            try {
                cases[path] = await get(path);
            }
            catch (e) {
                if (e)
                    throw e;
            }
        }
    }
    const map = await get('/state/map');
    for (const layer of map.layers) {
        const pixels = layer.compressedPixels;
        layer.compressedPixels = require('crypto').createHash('sha256').update(JSON.stringify(pixels)).digest('hex');
    }
    delete map.metaData.nonce;
    for (const name of ['Current', 'Total']) {
        for (const point of cases['/capabilities/' + name + 'StatisticsCapability'])
            delete point.timestamp;
    }
    cases['/state/map'] = map;
    const random = Math.random;
    try {
        Math.random = () => 0.5;
        const scan = await get('/capabilities/WifiScanCapability');
        save('scan.json', scan);
    }
    finally {
        Math.random = random;
    }
    delete cases['/capabilities/WifiConfigurationCapability'].details.signal;
    save('reference.json', cases);
    const commands = [
        ["BasicControlCapability", { action: "start" }],
        ["BasicControlCapability", { action: "pause" }],
        ["BasicControlCapability", { action: "home" }],
        ["BasicControlCapability", { action: "stop" }],
        ["CarpetModeControlCapability", { action: "enable" }],
        ["ConsumableMonitoringCapability/brush/main", { action: "reset" }],
        ["DoNotDisturbCapability", { enabled: false, start: { hour: 1, minute: 45 }, end: { hour: 3, minute: 30 } }],
        ["FanSpeedControlCapability/preset", { name: "turbo" }],
        ["WaterUsageControlCapability/preset", { name: "high" }],
        ["OperationModeControlCapability/preset", { name: "mop" }],
        ["SpeakerVolumeControlCapability", { action: "set_volume", value: 49 }],
        ["SpeakerTestCapability", { action: "play_test_sound" }],
        ["KeyLockCapability", { action: "enable" }],
        ["ObstacleAvoidanceControlCapability", { action: "disable" }],
        ["LocateCapability", { action: "locate" }],
        ["WifiConfigurationCapability", { ssid: "Sample", credentials: { type: "wpa2_psk", typeSpecificSettings: { password: "test" } } }],
        ["GoToLocationCapability", { action: "goto", coordinates: { x: 330, y: 100 } }],
        ["MapResetCapability", { action: "reset" }],
        ["PersistentMapControlCapability", { action: "disable" }],
        ["PendingMapChangeHandlingCapability", { action: "reject" }],
        ["MapSegmentationCapability", { action: "start_segment_action", segment_ids: ["foo_id"] }],
        ["ZoneCleaningCapability", { action: "clean", zones: [{ points: { pA: { x: 10, y: 10 }, pB: { x: 20, y: 10 }, pC: { x: 20, y: 20 }, pD: { x: 10, y: 20 } } }] }],
        ["AutoEmptyDockManualTriggerCapability", { action: "trigger" }],
        ["AutoEmptyDockAutoEmptyIntervalControlCapability", { interval: "off" }],
        ["MappingPassCapability", { action: "start_mapping" }],
        ["VoicePackManagementCapability", { action: "download", url: "https://example.invalid", language: "DE" }],
        ["ManualControlCapability", { action: "enable" }],
        ["ManualControlCapability", { action: "move", movementCommand: "rotate_clockwise" }],
        ["PetObstacleAvoidanceControlCapability", { action: "disable" }],
        ["CollisionAvoidantNavigationControlCapability", { action: "disable" }],
        ["CarpetSensorModeControlCapability", { mode: "avoid" }],
        ["MopDockCleanManualTriggerCapability", { action: "start" }],
        ["MopDockDryManualTriggerCapability", { action: "start" }]
    ];
    const writes = [];
    for (const [name, body] of commands) {
        const url = '/capabilities/' + name;
        const status = await new Promise((resolve, reject) => router.getRouter()({ method: 'PUT', url, body }, { sendStatus: resolve, status: reject }, reject));
        const readPath = name.split('/')[0];
        const path = '/capabilities/' + readPath;
        const entry = { url, body, status };
        if (cases[path] && name !== 'VoicePackManagementCapability')
            entry.read = await get(path);
        if (['BasicControlCapability', 'MopDockCleanManualTriggerCapability', 'MopDockDryManualTriggerCapability', 'MapSegmentationCapability'].includes(name) || name.endsWith('/preset')) {
            entry.attributes = (await get('/state/attributes')).slice(7).map(attr => attr.value ?? attr.level);
        }
        writes.push(entry);
    }
    save('commands.json', writes);
    process.exit();
})();
