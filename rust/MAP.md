# Valetudo Rust port

> This review describes the initial loopback port. See [device integration and software parity](DEVICE.md) for the current runtime options and remaining gaps.

**Local simulator integration only.** The original checkout at
`8f8ec1e383ffd2d7c6b9073f7799b26e353b3632` still owns the production entry
points. Seven independent Cargo workspaces retain their own lockfiles. The
2026-12-14 migration check reports **2,484 blockers**. See
[the delivery handoff](HANDOFF.md) for current results and commands,
[decisions](DECISIONS.md) for scope and [packaging](PACKAGING.md) for vendor builds.

## From original source to the local runtime

| Original boundary | Rust implementation | Exercised path and limit |
|---|---|---|
| [Valetudo.js](../backend/lib/Valetudo.js), [WebServer.js](../backend/lib/webserver/WebServer.js) | [app](app/PORTING.md) binds HTTP, selects a robot, owns services, streams and teardown | [HTTP comparison](checks/http_diff.py) covers middleware, routes, conditional downloads and errors. The standalone service listens on IPv4 loopback. |
| [Core](../backend/lib/core), [robots](../backend/lib/robots) | [robot](robot/PORTING.md) models state, dispatches capabilities and runs the mock | [Profile inventory](robot/tools/profiles.cjs) and [dispatch](robot/tests/dispatch.cjs) check registration and router behavior. Registration alone cannot verify firmware. |
| Vendor messages and map formats | [protocols](protocols/README.md) decodes MiIO, MSmart and vendor maps | [Binary samples](protocols/tests/maps.rs) cover valid, damaged and incremental data with bounded decoding. |
| Roborock, Dreame, Viomi and Midea implementations | [drivers](drivers/PORTING.md) owns sessions, reduces telemetry and sends commands | [Map uploads](checks/map_diff.py), [MiIO sessions](drivers/tests/session.rs) and [MSmart](app/src/tests/msmart.rs) use recorded data or synthetic peers. |
| Configuration, event store, scheduler, networking, updater and Phoenix | [services](services/PORTING.md) and [app host](app/src/host.rs) | [Timers](checks/timer_diff.py), [discovery and clock](checks/services_smoke.py), [staging and recovery](checks/updater_smoke.py) use private fixtures. |
| MQTT controller, Homie and Home Assistant discovery | [mqtt](mqtt/src/lib.rs) publishes snapshots and dispatches commands | [Broker lifecycle](checks/mqtt_lifecycle.py) checks original and Rust clients against a loopback peer. |
| [Frontend](../frontend/src) | [browser](browser/STATUS.md) implements the shell, controls, maps, video and settings in Rust/Wasm | [Paired UI](browser/tests/dom/compare.mjs) compares desktop and mobile using Happy DOM and Skia. [Vendor tests](checks/browser_vendor.py) cross the HTTP, SSE and firmware boundaries. |

The [snapshot](research/archme.json) and [crosswalk](research/architecture.md)
contain 104 components, 298 source anchors, 202 directed links and 43 sequences.
[The architecture review](ARCHITECTURE.md) identifies runtime evidence and
gaps by flow. Run `python3 -B rust/checks/architecture.py --check` to
validate the inventory. A mapped flow can still have untested branches.

## Build and verify

Use the [handoff environment](HANDOFF.md) from the repository root.
`sh rust/app/package.sh` builds the Wasm assets and embeds them in
`rust/app/target/dist/valetudo`. The [packaging guide](PACKAGING.md) describes
relocation and the optional original UI. For development, run
`sh rust/browser/build.sh` then `cargo run --locked --manifest-path rust/app/Cargo.toml`.
Without an explicit settings path the server creates a disposable mock.

Run `sh rust/checks/verify.sh` first, then `sh rust/checks/wasm.sh`.
The first builds twice, tests the seven crates, compares against JS and
exercises both host builds. The second checks the resulting release against
the frontend and synthetic vendors. [Parity notes](PARITY.md) describe the
focused checks. Run `rust-anything obligations . --check` separately to see
the open migration gate. No production switch has been made.
