import Worker from "web-worker";
import {pathToFileURL} from "node:url";

export default class TestWorker extends Worker {
    constructor(path, options) {
        if (path.endsWith("/valetudo.js")) {
            const shim = new URL("./wasm-fetch.mjs", import.meta.url);
            const source = `import "${shim}"; await import("${pathToFileURL(path)}");`;
            path = "data:text/javascript," + encodeURIComponent(source);
        }
        super(path, options);
    }
}
