#!/bin/sh
# Rebuild in a disposable checkout, then compare AJV diagnostics with Rust.
set -eu
cd "$(dirname "$0")/../.."
original=$(cd "${1:?Pass the JavaScript checkout}" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cp -R "$original/backend" "$original/util" "$work/"
ln -s "$original/node_modules" "$work/node_modules"
(
    cd "$work"
    node util/build_openapi_schema.mjs
    node <<'JS'
const spec = require("./backend/lib/res/valetudo.openapi.schema.json");
const validator = require("openapi-validator-middleware");
validator.init(spec);
const cases = [];
for (const [path, ops] of Object.entries(spec.paths)) {
    for (const [method, op] of Object.entries(ops)) {
        if (!op.requestBody) continue;
        const {schema, examples = {}} = op.requestBody.content["application/json"];
        const inputs = [{}, [], {unexpected: 1}, ...Object.values(examples).map(e => e.value)];
        for (const value of [null, true, -1, 99999, "!", {}, [null]]) {
            inputs.push(Object.fromEntries(Object.keys(schema.properties ?? {}).map(k => [k,value])));
        }
        for (const input of inputs) {
            if (input === undefined) continue;
            const params = Object.fromEntries((op.parameters ?? []).map(p => [p.name,"sample"]));
            const result = validator._validateRequest({method,path,body:input,params,headers:{"content-type":"application/json"}});
            cases.push({method:method.toUpperCase(), path, input, errors:result?.errors ?? null});
        }
    }
}
require("node:fs").writeFileSync("cases.json", JSON.stringify(cases));
console.log(cases.length,"OpenAPI cases from JavaScript");
JS
)
cmp rust/app/openapi.json "$work/backend/lib/res/valetudo.openapi.schema.json"
VALETUDO_SCHEMA_CASES="$work/cases.json" cargo test --locked --manifest-path rust/app/Cargo.toml generated_operations
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/rust/app/target}"
cargo build --locked --manifest-path rust/app/Cargo.toml
mkdir -p "$work/rust/checks"
cp rust/checks/original.cjs rust/checks/http_diff.py rust/checks/smoke.py "$work/rust/checks/"
ln -s "$original/frontend" "$work/frontend"
cp "$original/package.json" "$work/"
cd "$work"
PYTHONPATH=rust/checks VALETUDO_OPENAPI=1 python3 -B - <<'PY'
from http_diff import original, request
from smoke import ROOT, simulator
from pathlib import Path
import os,json
cfg=json.loads((ROOT/"backend/lib/res/default_config.json").read_text())
cfg["embedded"]=False
cfg["robot"]["implementation"]="MockValetudoRobot"
for key in ("ntpClient","networkAdvertisement","updater","mqtt"):
    cfg[key]["enabled"]=False
file=ROOT/"config.json"
file.write_text(json.dumps(cfg))
binary=Path(os.environ["CARGO_TARGET_DIR"])/"debug/valetudo"
with original(ROOT) as js, simulator(file,binary=binary) as rust:
    path="/api/v2/robot/capabilities/BasicControlCapability"
    status,_,spec=request(rust,"GET","/swagger/openapi.json")
    assert status==200 and path in spec["paths"]
    for asset in ("swagger-ui.css", "swagger-ui-bundle.js"):
        uri = "/swagger/" + asset
        upstream = request(js, "GET", uri)
        actual = request(rust, "GET", uri)
        assert upstream[0] == actual[0] == 200 and upstream[2] == actual[2], asset
    status, _, page = request(rust, "GET", "/swagger/")
    assert status == 200 and b"SwaggerUIBundle" in page and b"/swagger/openapi.json" in page
    for method,endpoint,body,status in [
        *[("PUT","/api/v2/events/mop_attachment_reminder/interact",{"interaction":v},400)
          for v in (True,1,[],{},False,"")],
        ("PUT",path,{"action":"wrong"},400),
        ("PUT",path,{"action":True},400),
        ("POST","/api/v2/timers",{"minute":61},400),
        ("PUT","/api/v2/valetudo/config/customizations",{"friendlyName":"!"},400),
        ("PUT",path,{"action":"start"},200),
        ("PUT",path,{"action":"stop"},200),
    ]:
        expected,actual=[request(port,method,endpoint,json.dumps(body)) for port in (js,rust)]
        assert expected==actual and actual[0]==status,(endpoint,expected,actual)
    print("Generated-schema HTTP checks passed")
PY
