# Local Rust delivery · 2026-12-14

> This review describes the initial loopback port. See [device integration and software parity](DEVICE.md) for the current runtime options and remaining gaps.

**The loopback simulator is available. Whole-repository parity is blocked.**
The host package runs a native Rust API and serves a Rust/Wasm browser.
The original npm application and production entry points remain unchanged at
`8f8ec1e383ffd2d7c6b9073f7799b26e353b3632`. Use this checkout for local
integration with synthetic inputs only. Older component audits describe earlier builds. [MAP.md](MAP.md) indexes the
current code and [DECISIONS.md](DECISIONS.md) explains the boundaries.

## Vendor builds · December 14, 2026

These packages were built for macOS arm64 from the same checkout with the Rust/Wasm browser embedded. The sizes below are executable file sizes. Embedded ARM size, flash use after compression and live memory use remain unmeasured.

| Executable | Models | Transport | Bytes | Reduction |
|---|---:|---|---:|---:|
| `valetudo` | 56 | Both | 22,802,256 | 0.0% |
| `valetudo-roborock` | 15 | MiIO | 19,876,160 | 12.8% |
| `valetudo-dreame` | 31 | MiIO | 20,174,464 | 11.5% |
| `valetudo-viomi` | 3 | MiIO | 19,589,904 | 14.1% |
| `valetudo-midea` | 6 | MSmart | 20,885,728 | 8.4% |

The universal package includes the simulator as one of the 56 registrations. Each vendor package rejected a missing configuration, the simulator and an example from each other family. The MiIO checks exercised uploads, recovery, room lists and restrictions against original JavaScript behavior. The Midea test started an isolated J12 session using temporary TLS credentials and verified the HTTP identity. No vacuum was contacted. See [packaging](PACKAGING.md#vendor-packages) for commands.

## Run from the repository root

This checkout already contains the CLI, the two dependency caches, npm
dependencies, the original built frontend and the DOM test dependencies.
The paths below are local to this checkout. With a common populated Cargo
cache and wasm-bindgen on PATH, omit the first three exports.

```sh
export PATH="$PWD/rust/.overnight/tools/bin:$PATH"
export CARGO_HOME="$PWD/rust/app/target/parity-cargo"
export VALETUDO_BROWSER_CARGO_HOME="$PWD/rust/browser/target/cargo"
export CARGO_NET_OFFLINE=true
export TMPDIR="$PWD/rust/app/target"
sh rust/app/package.sh
env -i PATH="" TMPDIR="$TMPDIR" PORT=8080 "$PWD/rust/app/target/dist/valetudo"
```

Open <http://127.0.0.1:8080/> in a browser supporting WebAssembly and ES
modules. The API is under `/api/v2` on that origin. Use `PORT=0` for a
free port and read the address on stderr. Ctrl-C stops the process and
removes the temporary settings and extracted browser. A forced stop can
leave temporary files. The executable needs writable temporary space.
It ships without a camera helper and needs no Node process.

For a comparison with the original built frontend, stop the first instance
and run the same executable with an explicit static directory.

```sh
env -i PATH="" TMPDIR="$TMPDIR" PORT=8080 VALETUDO_ASSETS="$PWD/frontend/build" \
  "$PWD/rust/app/target/dist/valetudo"
```

This switches only the frontend. An invalid override fails startup. Keep
private files outside the public tree. The development build in [MAP.md](MAP.md)
reads loose assets. Repackage after changing either the host or browser.
See [PACKAGING.md](PACKAGING.md) for build inputs and [app/PORTING.md](app/PORTING.md)
for explicit mock settings and synthetic vendor profiles.

## Repeat the checks

Run these sequentially after the exports above. Verification builds the
distribution twice and restores the standard debug binary after replay.
The Wasm checks consume those outputs. The last command reports a separate
migration decision and currently exits 1.

```sh
sh rust/checks/verify.sh
sh rust/checks/wasm.sh
rust-anything obligations . --check
```

The longer checks below use real timers. The browser cases require the
generated assets. The scheduled job and helper checks use the normal debug
executable from verification.

```sh
(
  cd rust/browser
  node tests/dom/shell.mjs cache
  node tests/dom/device.mjs polling
  node tests/dom/device.mjs consent
  node tests/dom/schedule-simulator.mjs scheduled
)
python3 -B rust/checks/camera_diff.py startup recover
```

The local build used Rust 1.100.1 on macOS arm64, the
`wasm32-unknown-unknown` target, wasm-bindgen 0.2.130 and Node 24.22.1.
Comparison tooling also needs Python 3, OpenSSL, rust-anything and the
existing checkout resources. No hardware or external accounts are needed.

## Integration evidence

The final sequential run of `sh rust/checks/verify.sh` and
`sh rust/checks/wasm.sh` finished at 12:56 UTC on 2026-12-14. Both
exited 0 on the rebuilt package. The [migration gate](#migration-gate)
still blocks release.

All **363 Rust tests** passed with none ignored. The per-crate totals were
106 drivers, 95 browser, 73 app, 34 services, 24 MQTT, 17 robot and 14
protocols. Formatting and Clippy with warnings denied passed in all seven
workspaces, including a separate wasm32 Clippy run for the browser.
Rustdoc with warnings denied also passed in all seven.

The architecture check validated 104 components, 298 anchors, 763 distinct
files, 202 directed links and 43 sequences. It checked 56 model entries
and 52 capability registrations. This is inventory coverage. The 39 links
outside the sequences still need individual behavioral evidence.

The following checks overlap. Their counts are separate observations.

| Boundary | Result |
|---|---|
| Saved replay | 86/86 HTTP cases in replay mode, normal binary restored afterwards. The saved suite normalizes timestamps, UUIDs and JSON key order. |
| Fresh replay | 46/46 using a temporary recording from the original, including 43 error responses. |
| Original backend | 97 Node tests passed with zero failures or skips. The driver live harness separately passed two Node tests. |
| HTTP differential | 390 matched, plus 18 media and rate-limit comparisons. Includes timer CRUD, gzip and deflate SSE, Basic Auth rotation, authenticated restart and conditional requests. |
| Process smoke | 33 mock writes with readbacks, stream delivery, persistence, failure responses, shutdown, ephemeral ports and clean restart. |
| Vendor integration | MiIO and MSmart peers, FDS upload and recovery, room and restriction checks on Roborock S7, Dreame D9 and Viomi V8. J12 used disposable TLS, HTTPS and MQTT. |
| Services | DNS-SD, SSDP/XML, NTP changes, local MQTT discovery and commands, staged inert updates and in-process recovery. |
| Scheduler | 46 timer HTTP and state comparisons, eight imported timer executions and seven warning or failure log comparisons matched. |

## Original overnight package evidence

The table below predates the vendor builds. Two locked builds on this host produced byte-identical executables and
assets. The relocated executable ran with an empty PATH. All 83 files
matched over HTTP. Fresh wasm-bindgen output matched the shipped pair and
all 333 Wasm imports came from the generated bindings. The earlier digest
in the packaging guide applies to its earlier build.

| Local artifact | Bytes | SHA-256 |
|---|---:|---|
| `rust/app/target/dist/valetudo` | 22,919,488 | `d1d4b15cc1f475d17217a54a7ef36d72e4a33f7119ab8798d3da607bdbea1795` |
| `rust/browser/target/assets/valetudo_bg.wasm` | 2,488,827 | `ff03d2f8c0ced02fb042b8ccfb4a55eead565c11a7df5e9bd3c130778d8e91b2` |

The delivery review reproduced stale range requests returning 206 or 500
instead of the original 200. It also found discrepancies in cache reloads,
validator precedence and failed preconditions. The shared static and log
handlers now check these before serving ranges. Two Rust regression tests,
21 new original-server comparisons and the embedded Wasm download tests
exercise the fix. The runner clears Python optimization and inherited
Cargo target-directory overrides so assertions run against local builds.

## Browser and real-time evidence

[wasm.sh](checks/wasm.sh) runs the exact server-delivered JS and Wasm pair
from a temporary directory with Node's module loader. It compares two
frontends using separate simulator instances of the same Rust host. The
paired checks matched 15 menu entries per profile, 17 desktop and 19 mobile
API responses, light and dark canvas hashes, state changes and two map
events each. This comparison does not navigate all 29 pages.

* Frontend geometry and the 12-frame original JSMpeg reference passed.
  The DOM suite matched 108 map frames across worker, local, restricted and
  error scenarios. It exercised controls, maintenance, setup, timers,
  diagnostics, auth, SSE and simulated update recovery.
* The S7 test carried start, a battery push, a rejected pause and ordered
  room cleaning over synthetic MiIO. The S8 test decoded synthetic UDP
  video through HTTP and Wasm, resized it, disabled access and released the
  socket. Nine helper scenarios passed, including four direct comparisons
  with the original process manager.
* Separate real-time checks passed for five-minute cache eviction,
  statistics and maintenance polling, camera consent, direct video,
  scheduled room cleaning across two minute ticks, the helper startup
  watchdog and failure cooldown recovery against the original.
* Node emitted module-format and experimental-feature warnings. The
  original MUI dialog reported missing layout for its anchor in Happy DOM.
  The shell failure scenario deliberately returns HTTP 401.

## Migration gate

`rust-anything obligations . --check` reported **2,484 blockers**. The
2,478 entries without a recorded case break down as follows. The other six
blockers concern the scanner's coverage of each family. Unenumerated sites
are diagnostics and must not be added to the blocker total.

| Family | Missing case records | Enumeration | Sites unlisted or unscanned |
|---|---:|---|---:|
| Export | 1,809 | Partial | 603 |
| Command | 0 | Unknown | 54 |
| Flag | 0 | Unknown | 54 |
| Route | 137 | Partial | 135 |
| Environment | 4 | Partial | 55 |
| Error path | 528 | Partial | 9 |

These counts measure registry evidence. They cannot tell how many features
work. The simulator comparisons do not close those obligations. No unit
gate result or fallback percentage can be inferred from the HTTP replay.
No bindings, waivers, attestations, app lift or production switch were made.

## Outstanding original behavior

* **Device integration.** The host uses supplied device snapshots, explicit
  synthetic keys and local peers. Physical identification, firmware variants,
  Wi-Fi provisioning, hardware capture, audio and Linux device packaging
  remain unverified or absent. Camera supervision requires opt-in and a
  trusted sibling helper. Disablement leaves the file intact and lasts for
  this process. Firmware stalls can delay commands. MiIO reserves space for
  bursts but finite buffers can still drop events.
* **Services and automation.** Loopback discovery, a simulated clock, private
  update mirrors and in-process Phoenix recovery stand in for multicast,
  interface enumeration, gateway checks, OS clock changes, release downloads,
  executable replacement, process tuning and reboot. Remote MQTT, real Home
  Assistant discovery and device timing are unverified. MQTT batches
  subscriptions and can coalesce snapshots. Commands do not survive restart.
* **HTTP.** The checkout lacks the optional generated OpenAPI schema. Swagger
  UI and that validation path are absent. Some writes accepted by the fallback
  validator can fail stricter startup checks. Globally routed IPv6 prefix
  discovery is missing. Basic Auth rejects some encodings Node accepts.
  Uncompressed SSE omits Express's charset and mock notification timing
  differs. Static trees must be trusted and stable. Live log history can grow
  without a bound. Nonstandard date strings and multiple ranges need further
  comparison.
* **Browser.** The [29-page inventory](browser/STATUS.md) documents render
  paths. Happy DOM and Skia cannot establish native layout, GPU rendering,
  touch, audio, browser authentication or downloads. Source-phase imports
  restrict browser compatibility. Route-level cache eviction, Material
  transitions, canonicalized hashes and Markdown/raw HTML can differ.
  Map expansion is limited to 16 megapixels. The video decoder targets
  MPEG-1 I/P frames with bounded packet and frame sizes.
* **Release.** Reproducibility on other hosts, vacuum resource budgets,
  hardware builds and performance parity remain open. Preserve the original
  app for comparison. Continue with the [flow review](ARCHITECTURE.md) and
  [differential checks](PARITY.md) before considering any switch.
