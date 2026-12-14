// Exercise the original manager, process and receiver with a loopback producer.
const assert = require("node:assert/strict");
const {setTimeout: sleep} = require("node:timers/promises");
const Manager = require("../../backend/lib/duststreaming/DuststreamerManager");
const [binary, port, mode] = process.argv.slice(2);
const manager = new Manager({
    duststreamerPath: binary, platform: "dreame_mr813", device: "/dev/video1",
    width: 640, height: 480, host: "127.0.0.1", port: Number(port)
});

async function run() {
    let packet, closed = false;
    manager.registerSubscriber({
        onClose(fn) { this.close = fn; },
        destroy() { closed = true; queueMicrotask(this.close); },
        write(data) { packet ??= data.toString("hex"); return true; }
    });
    for (let i = 0; i < 800; i++) {
        if (mode === "play" ? packet && manager.state === "streaming" : closed && manager.state === "failed") break;
        await sleep(10);
    }
    if (mode === "play") {
        assert.ok(packet);
        assert.equal(manager.state, "streaming");
        const exited = require("node:events").once(manager.duststreamerProcess.child, "exit");
        manager.stop();
        await exited;
    } else {
        assert.equal(manager.state, "failed");
    }
    assert.ok(closed);
    const observed = {packet: packet ?? null};
    if (mode !== "play") observed.available = manager.canSubscribe();
    if (mode === "recover") {
        await sleep(61_000);
        observed.recovered = manager.canSubscribe();
    }
    console.log(JSON.stringify(observed));
    await sleep(0);
}

run().finally(() => manager.stop()).catch(error => {
    console.error(error);
    process.exitCode = 1;
});
