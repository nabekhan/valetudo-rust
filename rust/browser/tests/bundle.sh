#!/bin/sh
# Compare the served files with a fresh generation, independently of build.sh.
set -eu
cd "$(dirname "$0")/.."
wasm-bindgen --target web --no-typescript --out-name valetudo --out-dir target/check-bindings \
    target/wasm32-unknown-unknown/release/valetudo_browser.wasm
printf '\nawait __wbg_init();\n' >> target/check-bindings/valetudo.js
cmp target/assets/valetudo.js target/check-bindings/valetudo.js
cmp target/assets/valetudo_bg.wasm target/check-bindings/valetudo_bg.wasm
node --input-type=module <<'NODE'
import {readFileSync, readdirSync, statSync} from "node:fs";
import assert from "node:assert/strict";
const base = "target/assets/";
const scripts = readdirSync(base, {recursive:true}).filter(path => /\.[cm]?[jt]sx?$/.test(path));
assert.deepEqual(scripts, ["valetudo.js"]);
const html = readFileSync(base+"index.html","utf8");
assert.deepEqual(html.match(/<script\b[^>]*>[\s\S]*?<\/script>/g), ['<script type="module" src="./valetudo.js"></script>']);
for (const [,path] of html.matchAll(/(?:href|src)="([^"]+)"/g)) {
    assert.ok(statSync(base+path).isFile(),path);
}
const fonts = readFileSync(base+"fonts.css","utf8");
for (const [,path] of fonts.matchAll(/url\(\.\/(.*?)\)/g)) {
    assert.ok(statSync(base+path).isFile(),path);
}
const glue=readFileSync(base+"valetudo.js","utf8");
assert.doesNotMatch(glue,/^\s*import\b/m);
assert.ok(glue.trimEnd().endsWith("await __wbg_init();"));
assert.doesNotMatch(glue,/\bimport\s*\(|\brequire\s*\(|\bexport\s+[^;\n]*\bfrom\s+['"]/);
const wasm=readFileSync(base+"valetudo_bg.wasm");
assert.ok(WebAssembly.validate(wasm));
const imports=WebAssembly.Module.imports(new WebAssembly.Module(wasm));
// wasm-bindgen's web target supplies this namespace inside valetudo.js.
assert.deepEqual([...new Set(imports.map(i=>i.module))],["./valetudo_bg.js"]);
assert.ok(imports.every(i=>i.kind==="function"));
assert.ok(glue.includes('"./valetudo_bg.js": import0'));
const files=readdirSync(base,{recursive:true});
assert.deepEqual(files.filter(name=>name.endsWith(".wasm")),["valetudo_bg.wasm"]);
for(const file of files.filter(name=>/\.(html|svg)$/i.test(name))){
    const markup=readFileSync(base+file,"utf8");
    if(file!=="index.html")assert.doesNotMatch(markup,/<script\b/i,file);
    assert.doesNotMatch(markup,/\son\w+\s*=|javascript\s*:/i,file);
}
console.log(files.filter(f=>statSync(base+f).isFile()).length,"files,",imports.length,"Wasm imports, generated bindings and web initialization.");
console.log("Generated JS and Wasm match. Shell and font resources resolve.");
NODE
