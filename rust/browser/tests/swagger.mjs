import assert from "node:assert/strict";
import {browser} from "./chrome.mjs";
import {simulator} from "./loopback.mjs";

await simulator("target/assets", url => browser(async ({call, evaluate, until, click, errors}) => {
    for (const width of [1200, 390]) {
        await call("Emulation.setDeviceMetricsOverride", {width, height: 844, mobile: width < 500, deviceScaleFactor: 1});
        await call("Page.navigate", {url: url + "/swagger/"});
        await until('document.querySelector(".swagger-ui .opblock-summary-control")');
        await click(".opblock-summary-control");
        await until('document.querySelector(".opblock-body")');
        assert.equal(await evaluate("document.documentElement.scrollWidth <= innerWidth"), true);
        assert.equal(await evaluate("document.body.textContent.includes('/api/v2/robot')"), true);
        assert.deepEqual(errors, []);
        console.log(width, "Swagger operations loaded and expanded");
    }
}));
