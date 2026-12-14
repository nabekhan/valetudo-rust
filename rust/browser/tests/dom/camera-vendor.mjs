// The S8 test supplies a synthetic MPEG transport stream over loopback UDP.
// Only the Rust camera endpoint connects it to the Wasm viewer.
import assert from "node:assert/strict";
import {mount, find, click, waitFor, route} from "./environment.mjs";
import {installCanvas} from "./canvas.mjs";

const port = Number(process.argv[2]);
assert.ok(Number.isInteger(port) && port > 0 && port <= 65535);
const base = "http://127.0.0.1:" + port;
try {
    await mount(base + "/#/robot/camera", undefined,
        w => installCanvas(w, {width:800,height:600,dpr:1,left:0,top:64}));
    // The camera advertises 640x480. Only a decoded sequence header can resize it.
    const canvas = () => find("#camera-viewer canvas");
    await waitFor(() => canvas()?.width === 96 && canvas().height === 64, 8000);
    const pixels = () => canvas().getContext("2d").getImageData(0,0,96,64).data;
    await waitFor(() => {
        const data = pixels();
        return data.some((v,i) => i%4 === 0 && Math.abs(v-data[i+1]) > 50);
    });
    await click("#camera-viewer");
    assert.equal(find("#camera-viewer").dataset.size,"fullscreen");
    await route("/options/valetudo");
    await waitFor(() => find("#camera-setting")?.textContent === "Disable");
    await click("#camera-setting");
    await click("[data-action=camera-disable]");
    await waitFor(() => find("#camera-setting")?.textContent === "Enable");
    assert.equal(find("#nav a[href='#/robot/camera']"),null);
    console.log("S8 UDP to HTTP to Wasm video, resize and disable passed");
    process.exit(0);
} catch (error) {
    console.error(error);
    process.exit(1);
}
