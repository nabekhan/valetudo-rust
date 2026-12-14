# Backend audit

> This review describes the initial loopback port. See [device integration and software parity](DEVICE.md) for the current runtime options and remaining gaps.

This checkout runs a native Rust server and four vendor families against loopback peers. It can exercise the firmware protocols and embedded service lifecycle with supplied observations. It cannot replace a running vacuum service on hardware. The browser was outside this audit.

## Reproduce

Run from the original repository root with cached Cargo dependencies, the existing Node workspaces, Python 3, OpenSSL CLI and rust-anything on PATH. Static asset checks use the existing frontend build.

```sh
sh rust/checks/backend.sh
```

[The runner](checks/backend.sh) uses the six independent workspaces and their lockfiles. It checks formatting, tests, all-target and all-feature Clippy with warnings denied, original JS oracles, an isolated copy of the HTTP replay cases, then rebuilds the normal binary for process tests. The JS programs run only as references and test peers. The replay report lives in a temporary directory. The architecture check reads the existing inventory without regenerating it.

For a focused vendor run, use the following commands. The Python checks start their own firmware peers and servers with disposable settings. The Viomi update test uses an inert local mirror.

```sh
unset VALETUDO_SERVICE_FIXTURE VALETUDO_CONFIG_PATH VALETUDO_PHOENIX_CYCLE_DATA VALETUDO_LOG_PATH VALETUDO_ASSETS PORT
cargo test --manifest-path rust/app/Cargo.toml --offline --locked tests::audit
cargo build --manifest-path rust/app/Cargo.toml --offline --locked
python3 -B rust/checks/vendor_smoke.py
python3 -B rust/checks/map_diff.py
```

## Results on this checkout

* Formatting and strict Clippy passed. All 238 Rust tests passed with none ignored. The counts were 62 app, 93 drivers, 22 MQTT, 12 protocols, 17 robot and 32 services.
* Isolated replay passed 86 of 86 HTTP cases. The build did not report a fallback rate. The separate original-server comparison passed 358 HTTP and 18 media and quota comparisons. The simulator process check passed 33 original writes and associated readbacks. These suites overlap.
* The driver, robot and MQTT reference checks passed. The wire test deliberately receives a subscription failure from its local peer. The process checks passed for simulator and vendor startup, service reconfiguration, shutdown, staging, recovery and MQTT lifecycle on both implementations.
* [map_diff.py](checks/map_diff.py) uploaded three binary maps to the normal Rust executable. It deserialized each HTTP map with the original ValetudoMap class and compared both JS base capability outputs to the corresponding Rust HTTP responses. All six comparisons matched, covering six Roborock rooms, six Dreame rooms and seven Viomi rooms. This isolates the capability projection. Independent parser evidence comes from the protocol and driver tests. After the full run, the map comparison was added to the runner. It and the vendor restart check then passed three consecutive runs with the shared synthetic MiIO decoder. The 11 audit integration tests also passed serially.

## What changed

* Roborock and Dreame advertised room and restriction capabilities but the getters could return HTTP 500 after a successful map upload. The JS base classes read the current map. [Shared Rust getters](drivers/src/map.rs) now project ordered segment IDs, names, materials, virtual walls and both restriction types from the normalized layers and entities for all four families. This also restores the room list used by MQTT command validation. Compare [MapSegmentationCapability](../backend/lib/core/capabilities/MapSegmentationCapability.js), [ValetudoMap](../backend/lib/entities/map/ValetudoMap.js) and [CombinedVirtualRestrictionsCapability](../backend/lib/core/capabilities/CombinedVirtualRestrictionsCapability.js).
* Embedded service startup previously had only a mock path. Services now resolve the profile from a supplied device snapshot before binding. The app uses the resolved implementation for the live transport, capability registration, firmware version, settings and services. Saving settings preserves `auto`. Standalone operation still requires explicit selection.
* [The device adapter](app/src/device.rs) connects the existing Wi-Fi parsers, Viomi carpet preference, Midea room store and resource checks, provisioning, obstacle image lookup and camera receiver to the live session. The connected UDP receiver starts on subscription, filters other senders and feeds MPEG-TS bytes through the driver's camera lifecycle. Disable or kill releases the socket and removes availability for this run.
* [Phoenix](app/src/lifecycle.rs) can checkpoint a vendor map and event store and restore them before the first live snapshot. A restored vendor map receives a new nonce. Only the simulator uses the compact pose/path checkpoint. [The process test](checks/vendor_smoke.py) checks both generations, firmware properties, port publication, event order, unchanged room labels, settings and release of the upload port. Its synthetic peer independently decrypts and authenticates the status request using OpenSSL and Python.

## Evidence by ArchMe flow

[ArchMe](research/archme.json) contains 43 sequences. `python3 -B rust/checks/architecture.py --check` checked 104 components, 298 original file anchors, 202 links and the [boundary order](research/architecture.md). This checks the inventory. The table identifies where behavior was observed. App test names below are searchable in [tests.rs](app/src/tests.rs) and [the integration modules](app/src/tests). Each row describes the exercised portion of the flow.

| Story IDs | Source comparison and runtime evidence |
| --- | --- |
| `receive_roborock`, `send_roborock` | Gzipped S6 sample uploaded to S7, encrypted room lookup and HTTP readback in `roborock_inherited_map_reads_and_ordered_room_timer`. Roborock oracle covers 15 models and 353 operations. |
| `receive_dreame`, `send_dreame` | Z10 map yielded six rooms and exact wall coordinates in `dreame_inherited_map_reads_from_fds`. D10s Plus image permission and encrypted Wi-Fi writes in `auto_dreame_wifi_and_obstacle_read_use_only_supplied_data`. Dreame oracle covers 31 models and 484 commands. |
| `receive_viomi`, `send_viomi` | `separate_fds_listener_publishes_viomi_map_and_http_readback`, three-family MiIO start and push test, Viomi vectors and `vendor_smoke.py` with a signed get_prop exchange. |
| `receive_midea`, `send_midea` | `j12_tls_https_mqtt_command_notification_and_map` exercises the TLS listeners, command correlation, notifications and map. Midea vectors include six models, error codes and expected command rejections. |
| `map_live`, `watch` | Map and attribute SSE, encrypted battery pushes, explicit polling, failures and shutdown in the app integration tests. `http_diff.py` compares compressed map events and headers. |
| `rooms`, `zones`, `goto` | Ordered IDs 17 then 16 with two passes reached app_segment_clean. `roborock_http_control_geometry_dock_drive_and_statistics` checks reordered, scaled and inverted coordinates on the wire. Broker test checks room selection and rejection. |
| `rename`, `restrict`, `reset_map` | Rename writes all labels and refreshes the mapping before the next upload. The control test checks save_map geometry. A rejected del_map preserves rooms, success publishes a default map and clears both getters. |
| `basic`, `preferences`, `docking`, `drive`, `stats` | Three-family start and firmware push tests, pause, stop, home, fan and water values, dock emptying, signed velocity, angular conversion, sequence ID, enable/disable and statistics in [audit.rs](app/src/tests/audit.rs). |
| `replace`, `event_response` | `consumable_interaction_only_retires_after_firmware_success` checks firmware error, retry, retirement and duplicate handling. The event oracle checks 82 cases. |
| `camera_view` | Two HTTP clients receive the same 188 bytes from the configured sender. Disabled access, wrong sender, kill, EOF, port release, unavailable source and quotas are covered by audit and media tests. The [supervised helper comparison](checks/camera_diff.py) also verifies process exit and decoding in Wasm. No hardware was used. |
| `save_timer`, `timer_run`, `now`, `sync` | HTTP timer CRUD and manual room job. The NTP test applies a synthetic offset and advances Tokio time through scheduled presets and cleanup. `auto_roborock_presets_gate_cleanup_and_wait_for_firmware` checks the second preset failing, then successful fan and water commands followed by the real five-second wait and start. |
| `recovery`, `logs` | Vendor checkpoint and process recovery, simulator memory limit and repeated generation guard, malformed snapshots, log level, disk output, multiline SSE and quota tests. |
| `check_version`, `install` | Stable and nightly mirror responses, dock and storage gates, redirects, interruption, checksum, expiry, tampering and staged replacement in the updater tests. `updater_smoke.py` checks cold and Phoenix branches. The replacement is an inert private file. |
| `boot`, `open`, `access`, `simulation` | All 56 registry entries exercised in standalone mode. Automatic selection tested for each vendor family. Binding failure, changing credentials, peer checks, static ranges, route errors and simulator commands compared through HTTP. No browser interaction was tested. |
| `provision`, `advertise` | Supplied link and scan observations, encrypted router configuration, Midea loopback provisioning, SSDP/XML and DNS-SD query, withdrawal, interface change and port conflict recovery. |
| `mqtt_setup`, `discover`, `publish_status` | `mqtt_lifecycle.py --original`, MQTT wire reference and local broker tests exercise connect, reconfiguration, subscriptions, discovery payloads, compressed maps, state and teardown. |
| `remote`, `event_topics` | [Broker tests](app/src/tests/broker.rs) exercise MQTT through the selected driver, retained event publication and clearing after a successful interaction. Home Assistant itself was not run. |

## Using the embedded path

Keep settings outside the static directory. Use `VALETUDO_CONFIG_PATH` for an existing disposable JSON file and `PORT=0` for a dynamic localhost HTTP port. The executable prints its bound addresses. Set `embedded` to true and `robot.implementation` to `auto` or an explicit vendor class. Supply the matching synthetic MiIO or MSmart transport inputs under `robot.implementationSpecificConfig` as described in [application integration](app/PORTING.md#selecting-a-vendor). These settings can be persisted on API writes. Use disposable values only.

Add a `device` object to the JSON in `VALETUDO_SERVICE_FIXTURE`. Without that object the embedded service fixture requires the explicit mock. Without the environment variable the executable requires standalone settings.

| Device field | Input and effect |
| --- | --- |
| `files` | Required dictionary of synthetic path keys to text. The registry reads model selectors and firmware versions here. MiIO configuration text must include a model, did and key for detection. Transport inputs are supplied separately. The [Viomi example](checks/vendor_smoke.py) boots without reading any firmware path on the host. |
| `link`, `addresses`, `scan` | Optional synthetic wireless link output, IP strings and scan output. Commands still use the selected vendor transport. |
| `provisioningPeer` | Explicit IPv4 loopback TCP endpoint for Midea Wi-Fi provisioning. Outside fixtures, `linuxWifi` uses the local service at 127.0.0.1 port 9999 by default. Without either setting the app rejects the write locally. The Midea driver field `provisioning_address` is now an optional socket address. |
| `images` | Optional dictionary of driver-approved image keys to base64 data. The map, firmware setting and capability gate access. Image bytes live in temporary files. Large fixtures are subject to environment size limits. |
| `camera` | Supply a nonzero UDP `port` with either an IPv4 loopback `peer` or `supervise: true`. Requires a camera-capable model and HTTP opt-in. See [process boundaries](app/PORTING.md#camera-supervision). |
| `files["/oem/slam/room_cfg02.settings"]` | Optional Midea JSON text. A malformed document yields empty room metadata on read and an error on rename, matching [MideaMapHacksProvider](../backend/lib/robots/midea/MideaMapHacksProvider.js). Changes survive driver reattachment within the process. The J15 test also verifies publication of the missing AI model warning despite malformed room data. |

For simulator-only startup use the self-contained `python3 -B rust/checks/smoke.py` example. It writes only temporary settings.

## Initial audit findings before the device integration changes

* **Host integration.** The executable does not read live device files, discover credentials, rotate a firmware token from disk, join Wi-Fi, invoke iw or mp3aplay, uninstall binaries or write room files on a device. Midea speaker testing still needs a host callback. The camera receiver accepts supplied packets and does no encoding. Its one-packet subscriber queues and blocked-write counters approximate Node backpressure. Hardware command effects, image capture and real-time stream quality remain unverified.
* **Concurrency.** A session serializes vendor operations. Slow firmware can stall subsequent HTTP and MQTT commands and map polling. The configured camera now runs independently during firmware waits. [RetryWrapper.js](../backend/lib/miio/RetryWrapper.js) awaits a forced handshake until connected. A lost refresh reply likewise blocked a synthetic Rust command for over a minute during this audit. Shutdown cancels the session. Do not assume a bounded retry count bounds elapsed time. Immediate polls can coalesce and a lagging consumer can miss updates beyond the 64-entry broadcast queue. The app republishes current state after lag.
* **Time and LAN.** The fixture applies NTP to robot time only. SSDP and DNS-SD are unicast on loopback with synthetic interfaces. The gateway probe uses UDP echo. Host clock changes, interface enumeration, multicast, ICMP, process priority and OOM tuning are outside the executable. Globally routed IPv6 local-prefix discovery is absent.
* **Recovery and updates.** Only an explicit local mirror supplies releases. Checksums, approval and staging run, but replacement targets a private non-executable file. No GitHub access, executable replacement, reboot or process exec occurs. Phoenix keeps PID and compiled version. Its private files are consumed once with an 8 MiB read limit each. Vendor transport sessions, parser caches and in-flight jobs are rebuilt or dropped. Recovery does not survive an external process exit. Simulator layers regenerate and its nonce is preserved.
* **HTTP and simulation.** Optional Swagger UI and generated request schema validation are absent. This checkout's Express fallback permits incomplete settings that strict startup can reject later. Malformed inputs can get stricter Rust errors. Plain SSE omits Express's charset parameter. The simulator publishes some state changes sooner than the original mock. The server serves available assets only. Diagnostics omit private arguments and environment data, and there is no V8 garbage collection interface.
* **Messaging.** The built-in MSmart broker implements the vendor subset. Automation MQTT uses a separate literal loopback broker. The client batches subscriptions, buffers up to 64 initial commands and can supersede older map revisions. Compressed bytes can differ despite equivalent decoded maps. QoS 1 can duplicate deliveries. Disconnect cleanup is bounded and a broker can retain stale filters. The simulator can publish status that the original mock leaves silent. External MQTT and live Home Assistant behavior remain unverified.

More detail is in [drivers](drivers/PORTING.md), [services](services/PORTING.md), [HTTP and lifecycle](app/PORTING.md) and [MQTT](mqtt/PORTING.md).
