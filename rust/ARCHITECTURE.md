# Integrated architecture review

> This review describes the initial loopback port. See [device integration and software parity](DEVICE.md) for the current runtime options and remaining gaps.

The [snapshot](research/archme.json) describes 43 sequences in seven groups.
The [source index](research/architecture.md) points to the original files for each
component at checkout `8f8ec1e`. This review follows the Rust runtime on loopback.
The checker matches all 257 forward messages to directed links and checks
71 replies in either direction across 104 components.
Eight components represent people, devices or external systems. The other 96
have 298 source anchors covering 280 distinct paths. Expanding directories
and removing duplicates gives 763 files. Anchor counts measure inventory coverage only.

The HTTP server serves the Rust Wasm module and routes API calls to one selected
robot. HTTP, MQTT and timers share the same capability dispatcher. The simulator
advances on polling. A vendor session owns its transport on a dedicated thread,
serializes commands and publishes cached snapshots. SSE and MQTT read those
snapshots. The event store also feeds recovery and MQTT. The embedded test mode
uses explicit synthetic inputs for platform services.

## Runtime findings

* [Roborock's reset](../backend/lib/robots/roborock/capabilities/RoborockConsumableMonitoringCapability.js)
  updates the [event store](../backend/lib/ValetudoEventStore.js) before returning.
  Rust formerly relied on a 64-slot broadcast for store writes. The
  `driver_event_store_precedes_reply_even_when_stream_consumer_lags` test left
  the receiver idle for 66 encrypted polls. Before the fix, the store lacked
  the depleted-brush record. [The session](drivers/src/live/device.rs) now
  awaits the [app observer](app/src/selection.rs) before completing the
  request. Replaying those records from the broadcast could resurrect a
  resolved alert, so only the observer mutates the store. A lagged state
  reader wakes MQTT and republishes current snapshots to SSE.
* [Valetudo.js](../backend/lib/Valetudo.js) logs robot initialization
  failures and exits. An invalid MiIO transport originally returned only
  the Rust error. Startup now attaches the log before transport selection
  and records a generic diagnostic on transport selection or bind failure.
  [The process test](checks/live_smoke.py) checks exit code 1, unchanged
  settings, both output destinations and absence of the synthetic secrets.
* [Scheduler.js](../backend/lib/scheduler/Scheduler.js) logs each matching
  timer. Rust lost the ID during planning. A synchronized-clock test saw zero
  execution records on the old path. [TimerJob](services/src/scheduler.rs)
  now carries the ID into [run_clock](app/src/runtime.rs). The test checks
  silence before the deadline and one record at dispatch. Failed executions
  identify the timer at error level. The scheduler now retains unsupported
  and invalid definitions as distinct outcomes. [Imported timer checks](checks/timer_diff.py)
  matched all seven warning and error messages by level, order and timer ID.
* [Camera supervision](app/src/duststreamer.rs) connects the manager to an
  explicitly selected sibling helper. The [session camera loop](drivers/src/live/camera.rs)
  owns video separately from firmware requests. Holding an encrypted start
  reply previously blocked a second subscription. Both viewers now receive
  a packet and disconnect on kill before that reply is sent.
* A single encrypted properties_changed request produced 150 original
  callbacks for each of two models. Rust previously reported 23 losses at
  callback 129, including the connection notification. The [MiIO worker](drivers/src/miio/session.rs)
  now reserves space for 32 additional state, map, poll and connection
  events. [The comparison](drivers/tests/session.rs) also waits for a
  command reply before draining the burst. Excess events can still be lost.
* The diagram describes dependencies conceptually. MiIO maps can arrive on
  a separate FDS HTTP listener after a cloud exchange. MSmart's device broker
  and the outbound home automation client are separate connections. The
  browser subscribes to named map and attribute events independently.
  [RobotRouter](../backend/lib/webserver/RobotRouter.js) polls for state and
  attributes while map reads use existing geometry. The port follows that split.

## Sequence evidence

Each row names an executable check and what it observed. Multiple links in one
row can exercise separate portions of a sequence. DOM checks use Happy DOM and
Skia. Synthetic UI fixtures capture requests and replies. Simulator and vendor
checks start the real Rust app. No hardware or external service participated.

### Robot protocols

| Story | Test and observation | Limit |
|---|---|---|
| `receive_roborock` | [S7 dashboard](checks/browser_vendor.py) uploaded a gzipped S6 sample, answered room lookup and observed a canvas change. [Room test](app/src/tests/audit.rs) matched MapUpdated to HTTP and checked wall and mop geometry. | Sample replay, no lidar acquisition. |
| `send_roborock` | [Wasm test](browser/tests/dom/vendor.mjs) issued start and an ordered segment timer. The [peer](checks/browser_vendor.py) verified encrypted app_start and app_segment_clean. [Broker test](app/src/tests/broker.rs) rejected stop without a success echo. | Local firmware responses only. |
| `receive_dreame` | [Z10 FDS test](app/src/tests/audit.rs) matched map SSE to GET, six rooms and virtual wall endpoints. [Map comparison](checks/map_diff.py) checked recovery after damage. | FDS and recorded data, limited frame histories. |
| `send_dreame` | [Three-family test](app/src/tests.rs) matched a D9 action and reply. [Embedded test](app/src/tests/audit.rs) exercised Wi-Fi and image permission. | No change to a real wireless interface. |
| `receive_viomi` | [Separate FDS test](app/src/tests.rs) requested an upload URL, sent converted_3790, compared vendor map ID, SSE and HTTP. [Recovery](checks/vendor_smoke.py) restored labels. | Synthetic MiIO endpoint. |
| `send_viomi` | [Encrypted commands](app/src/tests.rs) verified set_mode_withroom arguments and a battery push. [Process test](checks/vendor_smoke.py) authenticated get_prop. | Limited model and reply combinations. |
| `receive_midea` | [J12 test](app/src/tests/msmart.rs) sent a full map over the device broker and compared state SSE, map SSE and GET. [Parser tests](protocols/tests/maps.rs) exercise incremental updates. | Recorded frames and synthetic registration. |
| `send_midea` | [J12 TLS test](app/src/tests/msmart.rs) checked HTTPS health, subscriptions, B8 downlink bytes, nonce-correlated replies and resulting attributes. | Device broker supports the vendor subset. |

### Maps and rooms

| Story | Test and observation | Limit |
|---|---|---|
| `map_live` | [S7](checks/browser_vendor.py) changed the live canvas after FDS upload. [Map scenarios](browser/tests/dom/map.mjs) compared worker and local frames, paths, touch and failed-status recovery. | Pixel comparisons use Skia. The S7 test detects change without comparing exact pixels. |
| `watch` | [S7](browser/tests/dom/vendor.mjs) saw idle at 86% and cleaning at 73% after a props push. [State tests](app/src/tests.rs) also cover poll errors and shutdown. | Intermediate frames can coalesce. |
| `rooms` | [Dashboard and firmware](checks/browser_vendor.py) resolved Study and Hall and checked IDs 17 then 16 with two passes and custom ordering. [Map UI](browser/tests/dom/map.mjs) checked direct selections. | Vendor path uses a stored job. No physical cleaning. |
| `zones` | [Simulator](browser/tests/dom/simulator.mjs) submitted an edited zone. [S7 geometry](app/src/tests/audit.rs) verified app_zoned_clean with reordered coordinates and two iterations. | Mock zone command has no cleaning effect. |
| `goto` | [Simulator](browser/tests/dom/simulator.mjs) checked robot position and path end at [2560, 2681]. [S7](app/src/tests/audit.rs) verified scaled and inverted coordinates. | Straight simulated movement. |
| `rename` | [Editor](browser/tests/dom/map.mjs) exercised names and escaping. [S7 rename](app/src/tests/audit.rs) checked the complete name set, refreshed room mapping and Den after upload. | [Midea room storage](app/src/device/media.rs) survives a new device instance using a temporary filesystem. |
| `restrict` | [Map editor](browser/tests/dom/map.mjs) compared client requests. [S7](app/src/tests/audit.rs) verified wall and mop-zone save_map coordinates. | No navigation around actual restrictions. |
| `reset_map` | [S7 reset](app/src/tests/audit.rs) kept Den on rejection, then published a default map with empty rooms and zones after success. [Device UI](browser/tests/dom/device.mjs) covers confirmation. | No physical erasure or power cycle. |

### Cleaning and care

| Story | Test and observation | Limit |
|---|---|---|
| `basic` | [Simulator](browser/tests/dom/simulator.mjs) observed cleaning, paused, idle and returning. [S7](app/src/tests/audit.rs) checked pause, stop and charge commands. [Wasm](browser/tests/dom/vendor.mjs) displayed a rejected pause, kept cleaning status and restored the control. | Mock state notifications can arrive earlier than upstream. |
| `preferences` | [Dashboard](browser/tests/dom/simulator.mjs) read back fan, water and mode labels. [Firmware waits](app/src/tests/audit.rs) gated cleanup on preset success. | Supported combinations vary by model. |
| `docking` | [Controls](browser/tests/dom/controls.mjs) exercised available and disabled dock actions. [S7](app/src/tests/audit.rs) verified app_start_collect_dust. | Mop washing and drying use fixtures. |
| `drive` | [Keyboard test](browser/tests/dom/simulator.mjs) verified a 30-degree turn. [S7](app/src/tests/audit.rs) checked enable, negative velocity, angular conversion, sequence number and disable. | No physical motion or touch hardware. |
| `stats` | [Device tests](browser/tests/dom/device.mjs) exercised statistics display. [S7](app/src/tests/audit.rs) converted summary data into time 8, area 46 and count 3 with timestamps. | Synthetic history. |
| `replace` | [Care UI](browser/tests/dom/device-simulator.mjs) exercised counter reset. [S7](app/src/tests.rs) verified the brush identifier, rejection and subsequent success. | Depletion comes from supplied usage. |
| `camera_view` | [Camera](app/src/tests/audit.rs) checked 403 before consent, UDP sender filtering, two HTTP subscribers, kill, socket release and 503. [S8 viewer](browser/tests/dom/camera-vendor.mjs) decoded synthetic UDP via HTTP, resized and disabled playback. [Video](browser/tests/video-reference.mjs) compared 12 decoded frames. [Process comparison](checks/camera_diff.py) exercised helper arguments, output, exit, watchdogs and shutdown. | Synthetic producer. [Device mode](app/src/device.rs) persists disablement with a marker and leaves the helper intact. |

### Scheduled cleaning

| Story | Test and observation | Limit |
|---|---|---|
| `save_timer` | [Timer UI](browser/tests/dom/schedule-simulator.mjs) created, edited, read and removed weekly settings. [HTTP comparisons](checks/timer_diff.py) exercised imported definitions and side effects. | Time zones sampled, DST transitions incomplete. |
| `timer_run` | [Scheduled mode](browser/tests/dom/schedule-simulator.mjs) waited two real minute evaluations, observed the preset and delayed cleanup. [Clock test](app/src/tests/services.rs) checked dispatch logging and the five-second boundary. | Concurrent jobs may finish out of order. |
| `now` | [S7 Wasm](checks/browser_vendor.py) executed a disabled timer on demand and verified both room IDs on the wire. [Timer tests](app/src/tests.rs) propagated rejection. | No physical job completion. |
| `sync` | [Setup](browser/tests/dom/setup-simulator.mjs) saved NTP settings. [NTP peer](app/src/tests/services.rs) applied a −4500 ms offset to robot time, enabled scheduling and tested reconfiguration during I/O. | The optional host clock setter was excluded from software tests. |

### Service and maintenance

| Story | Test and observation | Limit |
|---|---|---|
| `event_response` | [S7 event test](app/src/tests.rs) kept the event active after a busy reply, retired it on reset and rejected a second interaction. [Notifications](browser/tests/dom/schedule.mjs) exercised UI refresh. | No physical counter. |
| `recovery` | [Phoenix](checks/vendor_smoke.py) restored a Viomi map with fresh nonce, labels, event order and auto selection. [Memory test](app/src/tests/updater.rs) bounded repeated generations. | [Process boot](checks/device_smoke.py) also consumes a supplied supervisor checkpoint. |
| `logs` | [Admin simulator](browser/tests/dom/admin-simulator.mjs) exercised diagnostics and received an updater line through SSE. [Logging test](app/src/tests/updater.rs) checked threshold, multiline records and quota. | Host diagnostics omit private arguments. [Browser tests](browser/tests/dom/shell.mjs) cover ranged log tails, rotation and bounded live history. |
| `check_version` | [Admin simulator](browser/tests/dom/admin-simulator.mjs) queried an inert local provider. [Updater tests](app/src/tests/updater.rs) exercised nightly selection, invalid metadata, no update and cancellation. | [Native releases](app/src/update/install.rs) use a pinned descriptor and local or HTTPS payload. |
| `install` | [Updater](app/src/tests/updater.rs) checked progress, checksum, approval expiry, corruption and apply. [Admin UI](browser/tests/dom/admin-simulator.mjs) followed a simulated restart. | The native installer tests use temporary, non-runnable files. |

### Local setup

| Story | Test and observation | Limit |
|---|---|---|
| `boot` | [Startup](app/src/tests.rs) checked registry selection, invalid inputs, occupied sockets and cleanup. [Automatic detection](checks/vendor_smoke.py) used supplied firmware files. | [Embedded startup](checks/device_smoke.py) uses private transport settings. [Linux detection](app/src/device/linux_info.rs) uses temporary model files. [Invalid transport](checks/live_smoke.py) records a redacted startup error. Configuration and model resolution can still fail before the file logger starts. |
| `open` | [Browser](browser/tests/dom/simulator.mjs) verified the served Wasm and bindings, dashboard, navigation and guards. [Comparison](browser/tests/dom/compare.mjs) checked desktop and mobile against the original. | [Chrome](browser/tests/simulator.mjs) matched desktop and mobile map dimensions, commands and navigation. |
| `provision` | [Setup UI](browser/tests/dom/setup.mjs) exercised scan, selection and save. [Embedded tests](app/src/tests/audit.rs) used synthetic Dreame scans and Midea TCP provisioning. | No Wi-Fi association. |
| `advertise` | [Discovery](app/src/tests/services.rs) changed settings through HTTP, verified announcement, withdrawal and rebind, and exercised 15-minute gateway probes with paused Tokio time. | Tests use local peers. Multicast and ICMP are optional in device mode. |
| `access` | [Auth editor](browser/tests/dom/simulator.mjs) triggered a Basic challenge and redacted readback. [HTTP differential](checks/http_diff.py) covered rotation and authenticated restart. | No native browser credential prompt. |
| `simulation` | [Process smoke](checks/smoke.py) drove 33 simulator writes and readbacks. [Mock reference](robot/tests/routes.rs) checked capabilities and state. | Simulated timing and inert capabilities follow mock semantics with documented differences. |

### Home automation

| Story | Test and observation | Limit |
|---|---|---|
| `mqtt_setup` | [Setup](browser/tests/dom/setup-simulator.mjs) checked redaction. [Broker lifecycle](checks/mqtt_lifecycle.py) checked config PUT, subscriptions, ready status, reconnect, counters and shutdown. | Local tests cover DNS and TLS. Remote brokers require opt-in. |
| `discover` | [S7 broker](app/src/tests/broker.rs) checked model and supported filters. [Lifecycle](checks/mqtt_lifecycle.py) parsed the vacuum discovery object and verified command and availability topics. | No Home Assistant instance. |
| `publish_status` | [Lifecycle](checks/mqtt_lifecycle.py) compared inflated map to HTTP, checked PNG payload, status, fan and republish. [Backpressure](mqtt/src/tests/lifecycle.rs) delayed PUBACK. | Mock can emit status where original lazy subscription stays silent. Older maps may be superseded. |
| `remote` | [Broker](checks/mqtt_lifecycle.py) sent HA START and retained STOP, observed cleaning, then verified pause after reconfiguration. [S7](app/src/tests/broker.rs) checked successful and failed commands. | MQTT peer supplies HA messages. QoS 1 permits duplicates. |
| `event_topics` | [Retained brush test](app/src/tests/broker.rs) followed HTTP consumable polling through encrypted MiIO, retained event publication, MQTT interaction and firmware reset. The HTTP event remained unprocessed until acknowledgment, then the retained active list cleared. | Notifications may coalesce. Disconnected consumers depend on retained state. |

## Source groups and runtime links

Look up the complete original anchor list by node ID in the
[crosswalk](research/architecture.md). Related nodes below share an execution
path. The last column points into the evidence and limits above. Nodes with no
source files identify the peer or test harness. Of 202 diagram links, 39 have
no message in either direction in a sequence. These cover app startup, module
selection, router mounting, page navigation and view composition. Startup and
registry tests exercise constructor selection. Route and dispatch comparisons
exercise the mounted pages and capabilities. There is no per-link trace of all
202 edges.

| Component | Runtime or peer path under rust/ | Example flows |
|---|---|---|
| `root.owner` | `browser/tests/dom` | `open`, `rooms` |
| `root.firmware` | `checks/browser_vendor.py`, `app/src/tests/msmart.rs` | `send_roborock`, `receive_midea` |
| `root.ha`, `root.broker` | `checks/mqtt_lifecycle.py`, `app/src/tests/broker.rs` | `remote`, `discover`, `event_topics` |
| `root.clock`, `root.lan` | `app/src/tests/services.rs` | `sync`, `advertise` |
| `root.github` | `checks/updater_smoke.py` | `check_version`, `install` |
| `root.camera` | `app/src/duststreamer.rs`, `checks/camera_peer.py` | `camera_view` |
| `root.server`, `root.server.boot` | `app/src/main.rs`, `app/src/selection.rs` | `boot`, `simulation` |
| `root.server.drivers`, `root.server.drivers.registry`, `root.server.robot.factory` | `robot/src/registry.rs`, `drivers/src/live/device.rs` | `boot`, `simulation` |
| `root.server.drivers.mock` | `robot/src/mock.rs`, `robot/src/map.rs` | `simulation` |
| `root.server.drivers.miio` | `protocols/src/miio.rs`, `drivers/src/miio` | `receive_dreame`, `send_viomi` |
| `root.server.drivers.msmart` | `protocols/src/msmart`, `drivers/src/msmart` | `send_midea` |
| `root.server.drivers.roborock`, `root.server.drivers.roborock.adapter`, `root.server.drivers.roborock.roborock_map` | `drivers/src/roborock`, `protocols/src/maps/roborock.rs` | `send_roborock`, `receive_roborock` |
| `root.server.drivers.dreame`, `root.server.drivers.dreame.adapter`, `root.server.drivers.dreame.dreame_map` | `drivers/src/dreame`, `protocols/src/maps/dreame.rs` | `send_dreame`, `receive_dreame` |
| `root.server.drivers.viomi`, `root.server.drivers.viomi.adapter`, `root.server.drivers.viomi.viomi_map` | `drivers/src/viomi`, `protocols/src/maps/threeirobotix.rs` | `send_viomi`, `receive_viomi` |
| `root.server.drivers.midea`, `root.server.drivers.midea.adapter`, `root.server.drivers.midea.midea_map` | `drivers/src/midea`, `protocols/src/maps/midea.rs` | `send_midea`, `receive_midea` |
| `root.server.robot`, `root.server.robot.model`, `root.server.robot.caps` | `robot/src/lib.rs`, `robot/src/registry.rs`, `drivers/src/live/mod.rs` | `boot`, `open`, `basic` |
| `root.server.robot.geometry`, `root.server.robot.state` | `protocols/src/maps`, `drivers/src/map.rs`, `drivers/src/live/device.rs` | `receive_viomi`, `map_live`, `watch` |
| `root.server.robot.stream`, `root.server.robot.wifi` | `app/src/device.rs`, `drivers/src/live/camera.rs`, `drivers/src/wifi.rs`, `drivers/src/msmart/provision.rs` | `camera_view`, `provision` |
| `root.server.http`, `root.server.http.express` | `app/src/http.rs`, `app/src/http/files.rs`, `app/src/browser.rs` | `open`, `access` |
| `root.server.http.snapshot`, `root.server.http.sse` | `robot/src/lib.rs`, `app/src/stream.rs`, `app/src/http/encoding.rs` | `map_live`, `watch`, `logs` |
| `root.server.http.routes`, `root.server.http.routes.dispatch` | `app/src/http/routes.rs`, `robot/src/dispatch.rs` | `open` |
| `root.server.http.routes.clean`, `root.server.http.routes.steer` | `robot/src/dispatch.rs`, `drivers/src/roborock` | `basic`, `goto`, `drive` |
| `root.server.http.routes.tuning`, `root.server.http.routes.dock` | `robot/src/dispatch.rs`, `robot/src/mock.rs` | `preferences`, `docking` |
| `root.server.http.routes.layout`, `root.server.http.routes.saved` | `robot/src/dispatch.rs`, `drivers/src/roborock/map.rs` | `rename`, `reset_map` |
| `root.server.http.routes.care`, `root.server.http.routes.extras` | `robot/src/dispatch.rs`, `drivers/src/roborock/reports.rs`, `app/src/http/media.rs` | `replace`, `stats`, `camera_view`, `provision` |
| `root.server.http.alerts`, `root.server.http.automation` | `app/src/runtime.rs`, `services/src/events.rs`, `services/src/scheduler.rs` | `event_response`, `save_timer`, `now` |
| `root.server.http.connections`, `root.server.http.system`, `root.server.http.versions` | `services/src/lib.rs`, `services/src/system.rs`, `app/src/update.rs` | `mqtt_setup`, `logs`, `check_version` |
| `root.server.runtime`, `root.server.runtime.config` | `services/src/config.rs`, `services/src/discovery.rs`, `services/src/lib.rs` | `boot`, `access`, `advertise` |
| `root.server.runtime.events`, `root.server.runtime.handlers` | `services/src/events.rs`, `app/src/runtime.rs`, `app/src/selection.rs` | `event_response`, `event_topics` |
| `root.server.runtime.logger` | `services/src/logging.rs`, `app/src/stream.rs` | `logs` |
| `root.server.runtime.memory`, `root.server.runtime.phoenix` | `app/src/lifecycle.rs`, `services/src/phoenix.rs` | `recovery` |
| `root.server.network`, `root.server.network.announce` | `services/src/discovery.rs`, `app/src/discovery.rs` | `advertise` |
| `root.server.network.stabilizer`, `root.server.network.ntp` | `app/src/host.rs`, `services/src/ntp.rs` | `advertise`, `sync` |
| `root.server.scheduler`, `root.server.scheduler.schedule`, `root.server.scheduler.executor` | `services/src/scheduler.rs`, `app/src/runtime.rs` | `save_timer`, `timer_run` |
| `root.server.scheduler.actions`, `root.server.scheduler.presets` | `services/src/scheduler.rs`, `app/src/runtime.rs` | `timer_run`, `now` |
| `root.server.updater`, `root.server.updater.workflow` | `services/src/updater/mod.rs`, `app/src/update.rs` | `check_version`, `install` |
| `root.server.updater.check`, `root.server.updater.releases` | `services/src/updater/catalog.rs`, `services/src/updater/worker.rs` | `check_version` |
| `root.server.updater.download`, `root.server.updater.apply` | `services/src/updater/worker.rs`, `services/src/updater/storage.rs` | `install` |
| `root.server.mqtt`, `root.server.mqtt.controller` | `mqtt/src/lib.rs`, `mqtt/src/connection.rs`, `app/src/runtime.rs` | `mqtt_setup` |
| `root.server.mqtt.commands`, `root.server.mqtt.topics` | `mqtt/src/topics.rs`, `mqtt/src/lib.rs` | `remote`, `event_topics` |
| `root.server.mqtt.publish`, `root.server.mqtt.discovery` | `mqtt/src/state.rs`, `mqtt/src/discovery.rs` | `publish_status`, `discover` |
| `root.ui`, `root.ui.app`, `root.ui.shell` | `browser/src/web/mod.rs`, `browser/src/shell.rs`, `browser/src/web/pages.rs` | `open`, `provision` |
| `root.ui.client`, `root.ui.settings` | `browser/src/web/api.rs`, `browser/src/web/settings.rs`, `browser/src/web/setup.rs` | `access`, `mqtt_setup`, `sync` |
| `root.ui.controls` | `browser/src/web/dashboard`, `browser/src/controls.rs` | `basic`, `preferences`, `docking` |
| `root.ui.maps`, `root.ui.maps.canvas`, `root.ui.maps.render` | `browser/src/web/canvas`, `browser/src/render.rs`, `browser/src/web/live.rs` | `map_live` |
| `root.ui.maps.edit`, `root.ui.maps.live` | `browser/src/web/canvas/actions`, `browser/src/editor`, `browser/src/web/maps.rs` | `rename`, `restrict`, `rooms`, `zones` |
| `root.ui.device`, `root.ui.device.manual`, `root.ui.device.video` | `browser/src/web/device`, `browser/src/web/manual.rs`, `browser/src/web/video.rs` | `drive`, `camera_view` |
| `root.ui.device.stats`, `root.ui.device.supplies` | `browser/src/web/device/stats.rs`, `browser/src/web/device/care.rs` | `stats`, `replace` |
| `root.ui.admin`, `root.ui.admin.dashboard`, `root.ui.admin.diagnostics` | `browser/src/web/admin.rs`, `browser/src/web/live.rs` | `logs` |
| `root.ui.admin.timers`, `root.ui.admin.notices`, `root.ui.admin.updates` | `browser/src/web/timers.rs`, `browser/src/web/notices.rs`, `browser/src/web/admin.rs` | `save_timer`, `event_response`, `install` |

## Running the checks

Use the original checkout with the existing Node workspaces, generated build
metadata and protobufs, browser test dependencies, Rust Wasm target,
wasm-bindgen 0.2.130, Rust Anything, Python 3 and OpenSSL. From the repository
root the offline caches used for this review are available as follows.

```sh
export CARGO_HOME="$PWD/rust/app/target/parity-cargo"
export VALETUDO_BROWSER_CARGO_HOME="$PWD/rust/browser/target/cargo"
export CARGO_NET_OFFLINE=true
export PATH="$PWD/rust/.overnight/tools/bin:$PATH"
export TMPDIR="$PWD/rust/app/target"

python3 -B rust/checks/architecture.py --check
sh rust/checks/verify.sh
python3 -B rust/checks/browser_vendor.py --package
(
  cd rust/browser
  node tests/reference.mjs --check
  node tests/video-reference.mjs --check
  for profile in desktop mobile; do
    node --disallow-code-generation-from-strings --frozen-intrinsics tests/dom/compare.mjs "$profile"
    node --disallow-code-generation-from-strings --frozen-intrinsics tests/dom/compare.mjs "$profile" navigation
    node --disallow-code-generation-from-strings --frozen-intrinsics tests/dom/compare.mjs "$profile" provision
    node --disallow-code-generation-from-strings --frozen-intrinsics tests/dom/compare.mjs "$profile" controls
    node --disallow-code-generation-from-strings --frozen-intrinsics tests/dom/compare.mjs "$profile" readonlyWifi
  done
  sh tests/dom/run.sh
  node tests/dom/schedule-simulator.mjs scheduled
  for scenario in directVideo consent polling; do
    node tests/dom/device.mjs "$scenario"
  done
  node tests/dom/shell.mjs cache
)
```

The architecture check reads the snapshot, expands directory anchors, parses
JSON and matches 56 exported model classes to the anchored source and
the Rust registry. It checks that the union of standalone and embedded
capabilities matches both the Express registration table and the dispatch
fixtures. It also validates the flow and component references in this file. It does not run the
behavioral tests. The verification script builds the package twice, compares
the artifacts, runs package and backend checks and launches the vendor
browser scenarios with the normal debug server. The separate package command
runs the same vendor scenarios against the standalone release. Both modes
compare the served bindings and Wasm byte for byte with the module loaded
by Node. Use the long scenarios separately when diagnosing timing issues.
They include real one-minute and five-minute waits.

For local integration, run the following from the same shell and open the
printed loopback address. Ctrl-C stops the process and removes its disposable
settings. Use [the app guide](app/PORTING.md) for synthetic transport settings.
Each crate keeps its own workspace and lockfile.

```sh
env -i PATH="" TMPDIR="$TMPDIR" PORT=0 "$PWD/rust/app/target/dist/valetudo"
```

## Results and boundaries

The item 44 follow-up passed 361 Rust tests across the browser (95), app
(71), drivers (106), MQTT (24), protocols (14), robot (17) and services
(34). All seven crates passed formatting, strict Clippy and Rustdoc.
The release executable and browser assets matched across two builds.
The [camera checks](checks/camera_diff.py) ran against the development and
packaged executables. The packaged app also passed the separate 15-second
startup watchdog and real cooldown checks. The held-firmware test passed
eight consecutive runs. [Timer comparison](checks/timer_diff.py) found
zero Rust log matches for seven original warnings and errors before the
fix and seven matches afterward. No expected outputs were replaced.

The earlier architecture run passed 354 Rust tests across the browser (95), app (69),
drivers (101), MQTT (24), protocols (14), robot (17) and services (34).
Formatting, strict Clippy including wasm32, and Rustdoc with warnings denied
passed. Two local release builds produced identical browser assets and
executables. The package checks exercised relocation and startup without a
Node runtime. The 97 original backend tests passed.

Backend comparisons included 86 saved and 46 fresh replay cases, 369 HTTP
comparisons, 18 media and quota comparisons, 46 timer comparisons and eight
imported timer executions. The capability suite covered 52 registered names
across 38 Express router classes and 251 dispatch cases. These suites overlap.
The browser comparison matched 15 routes on each profile, with 17 desktop and
19 mobile API responses. The map suite matched 108 frames. The separate
wall-clock test observed the scheduled segment cleanup and preset delay.

The S7 and S8 browser checks passed with both executables. The viewer decoded
a 96 × 64 color stream through a 640 × 480 camera profile. The UI disabled
the camera, after which the stream returned 403 and the UDP port was free.
The complete DOM suite passed, including the four simulator workflows.
Direct camera navigation, focused consent, real-time statistics and
maintenance polling, and five-minute inactive cache eviction also passed. A separate
syntax pass using the installed TypeScript parser found no parse diagnostics
in the 683 anchored JS, TS and TSX files. It did not type-check them.

A focused rerun after full verification exposed a timeout in the new lag
test. It had sent a handshake reply without checking driver readiness. The
test now waits for LocalReady before leaving the stream idle. Seven focused
tests then passed 12 consecutive runs with the same timeouts and assertions.
The complete backend runner passed again after that change.
The initial camera harness attempted one oversized UDP datagram. The host
rejected it before delivery. The test now sends at most seven complete
188-byte transport packets per datagram and checks decoded size and color.
Node emitted module-type and experimental-feature warnings. No package
metadata or reference outputs were changed.

The initial review excluded hardware operations, live network discovery,
external brokers, hardware video capture, real release replacement,
native browser rendering and the remaining differences in
[backend behavior](BACKEND.md), [HTTP parity](PARITY.md) and
[browser behavior](browser/STATUS.md). Transport overload can still drop
events before a driver generates a store change. Slow firmware can delay
other operations on that session. The observer waits on the service mutex,
so code holding that mutex must release it before calling the driver.
The review does not establish production equivalence or change the migration
gate. The original npm entry points remain in place.
