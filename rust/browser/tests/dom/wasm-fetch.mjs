// Node has no file: fetch. Feed only the generated module's local Wasm
// request to wasm-bindgen as bytes. Network requests use the normal fetch.
import {readFile} from "node:fs/promises";
const fetch = globalThis.fetch;
globalThis.fetch = (input, ...args) => {
    if (input instanceof URL && input.protocol === "file:" && input.pathname.endsWith("/valetudo_bg.wasm")) {
        return readFile(input);
    }
    return fetch(input, ...args);
};
