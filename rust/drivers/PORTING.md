# Robot session integration

Use `valetudo_drivers::live` to run one selected vendor behind
`valetudo_robot::ValetudoRobot`. The lower-level sections describe the
individual transports and adapters for callers that own their event loops.

| Original under backend/lib | Native implementation |
| --- | --- |
| core/ValetudoRobotFactory, robots/index | `registry::resolve`, `ModelProfile::family`, `live::Config::select` |
| core/ValetudoRobot and vendor subclasses | `live::Session`, `live::LiveRobot`, `live::Driver` |
| webserver/RobotRouter and CapabilitiesRouter | `Robot::request`, `valetudo_robot::dispatch`, `LiveRobot::request_async` |
| State and map callbacks | `LiveRobot::snapshot`, `LiveRobot::changed`, `Session::updates` |
| valetudo_events/events | `Update::Raise` contains the serialized entity and `Update::Processed` carries its ID |

## Live JS comparisons

With the original Node dependencies installed, run `cargo test --offline --locked original_telemetry` from this directory. The test scripts run the original reducers with synthetic properties and event sinks. They bypass device startup. Rust uses disposable loopback sessions. Compare 170 Roborock, 114 Dreame, 248 Viomi and 660 Midea transitions across 12 models, including status and error changes, attachments, preset selection, event ordering and requests for map polls.

[The map process check](../checks/map_diff.py) feeds matching uploads to independent JS and Rust vendor implementations. It verifies the full HTTP map, a failed update, a second valid upload with a new UUID, room names and virtual restrictions. Normalized comparisons omit the random UUID only after validating it. The original backend supplies all three binary fixtures.

## Application ownership

1. Resolve the caller's implementation, embedded flag and offline
   `registry::DeviceInfo`. For the simulator, use `Robot::default()` or the
   existing deterministic constructor. For a vendor, call
   `live::Config::select(implementation, embedded, &info)?`. Embedded
   `auto` uses the registry order. The config retains the resolved profile.
   Call `config.firmware(read)` with a snapshot reader and set
   `config.low_memory` for an embedded low-memory host.
2. Select `live::Transport::Miio` for Roborock, Dreame and Viomi or
   `live::Transport::MSmart` for Midea. Pass an explicit transport config
   as documented below. Await `live::Session::bind(config, transport)`.
   The wrong transport, failed bind and missing model return errors.
   Use `bind_with` to install Wi-Fi, camera, speaker, room or other host
   providers before dispatch starts. The callback receives a borrowed
   `live::Driver`. Later, `session.robot.0.with_driver(callback).await`
   supports camera callbacks, subscriptions and obstacle image openers.
   Run only short synchronous operations here. Re-entering the command
   queue inside a callback can deadlock the owner.
   For an event store, use `bind_with_events` as in
   [the app adapter](../app/src/selection.rs). Its additional async observer
   applies Raise and Processed in order before command completion, including
   changes during startup. Keep it short and never wait on the driver from
   the observer. Release service locks before submitting work to the session.
3. Keep the session, merge `session.routes.clone()` into the main Axum
   router and serve `session.uploads.clone()` if present on the separate
   FDS listener. The application owns those HTTP listeners. MiIO sockets
   and MSmart TLS listeners are owned by the session. The bound addresses
   are available through `session.endpoints`. For local MiIO commands,
   wait for `Update::Miio(event)` with `*event == miio::Event::LocalReady`
   to confirm the initial handshake. Unhandled MiIO requests
   can be answered using `LiveRobot::reply`.
4. Use `session.robot.clone().boxed()` or `Robot::default().boxed()`
   for a runtime-selected `Box<DynRobot>`. Synchronous calls that need
   firmware block the calling thread. The owner has its own Tokio runtime.
   From async request handlers clone `session.robot.0`, release shared
   application locks and await `handle.request_async(method, path, &body)`.
   Both paths use the same API v2 router. For native internal callers
   `handle.execute(capability, operation, positional_args)` is synchronous
   and preserves typed errors. Never pass unvalidated external method names
   to this internal API.
5. Drain `session.updates.recv().await` continuously, including any startup
   notifications. For Attributes or Map, publish the full state first and
   then the corresponding attribute array or map. Use `handle.snapshot()`
   for consistent cached data. Calling the HTTP state or attributes GET
   from a publication loop would trigger another firmware poll.
   `snapshot.state()` creates the full RobotState. Maps share storage
   across attribute changes. When using the event observer, ignore Raise and
   Processed on this stream to avoid applying the same change twice.
   Fault reports background errors. Forward unmatched transport events as
   appropriate. The broadcast queue holds 64 notifications. On lag,
   resynchronize from the latest snapshot. Missed event payloads cannot
   be recovered from the snapshot. A dedicated handle can instead await
   `changed()` for coalesced state changes when event details are unnecessary.
6. Stop the host listeners and await `session.shutdown()` to interrupt
   in-flight operations, close pending callers and release sockets.
   Dropping the owner also signals shutdown. Client clones retain cached
   state and cannot keep the transport running.

Commands and reducer work serialize. A long capability can delay later
updates or timers. The bounded command queue holds 64 requests. A full
queue rejects synchronous calls. A submitted operation can finish after
the caller stops waiting. Host opt-in, validation middleware, binary media
responses, event persistence, SSE delivery and startup configuration belong
to the application. The application entry point remains unchanged.

## Session verification

Run in rust/drivers with the original backend dependencies available.
See [robot verification](../robot/PORTING.md) for the Express and simulator comparisons.

```sh
cargo fmt --check
cargo build --offline --locked
cargo test --offline --locked
cargo clippy --offline --locked --all-targets --all-features -- -D warnings
cargo doc --offline --locked --no-deps
cargo test --offline --locked --test session live::
cargo test --offline --locked --test midea live_
node --test tests/live.cjs
```

The loopback tests cover discovery in both modes across 55 models, encrypted
UDP commands and pushes, TLS MQTT requests and B8 replies, map polling,
a real HTTP FDS upload and room-name lookup, incremental map publication,
extension replies, error recovery, event IDs and shutdown. The two JavaScript
characterization tests check the original router error formats and partial
state mutation before a failed preset conversion. They skip the transport
constructor and shut down the base capabilities directly.

# MiIO sessions

This independent Cargo workspace implements the MiIO boundary between firmware
and the Roborock, Dreame and Viomi adapters. It depends on the existing robot
registry and protocol crate. Node is used only for the optional upstream checks.

| Original under backend/lib | Rust API |
| --- | --- |
| core/ValetudoRobotFactory | `Model::select`, `Model::profile`, `Model::vendor` |
| miio/Codec, Stamp, MiioHeader | `valetudo_protocols::miio`, one codec per endpoint |
| miio/MiioSocket, RetryWrapper, Dummycloud | `Session::bind`, `Client::command`, `Client::reply`, `Session::shutdown` |
| robots/MiioValetudoRobot | `Config`, `Options`, `Interface`, `Error`, `Event`, `Config::gslb_router`, `upload_router` |
| robots/{roborock,dreame,viomi} cloud handlers | `miio/adapter.rs` dispatches property, map, notification and poll events |
| common MiIO and Roborock Wi-Fi capabilities | `Client::standalone_wifi_status`, `Client::set_wifi_configuration` |

## Integration

1. Depend on `valetudo-drivers = { path = "../drivers" }` and use
   `valetudo_drivers::miio`. Call `Model::select(implementation, embedded, &info)`
   with `valetudo_robot::registry::DeviceInfo`. The embedded `auto` selector uses
   the caller's offline snapshot. Explicit selection takes registry implementation
   names. Midea and Mock belong to separate transports.
2. Supply the unsigned device ID and two separate 16-byte keys to
   `Config::new(device_id, local_secret, cloud_secret)`. Helpers `device_id` and
   `secret` convert signed decimal IDs and raw or hex values. Set `token_provider`
   to a nonblocking closure if local tokens can change. The default reuses the
   initially supplied token. The library reads no settings or device files.
3. Addresses default to loopback. The local socket uses an ephemeral port and
   targets 54321. Dummycloud listens on 8053. Override bind addresses and
   `local_peer` for disposable peers. Set `advertised_ip` independently of the
   bind address. The advertised cloud port stays 8053 and the default upload
   prefix uses 8079. Create `config.gslb_router()` before moving config into
   `Session::bind(model, config).await`. Merge discovery into the main Axum
   router and serve `upload_router(handle_upload)` on the FDS listener. The
   callback receives filename, query and bytes. The caller owns both HTTP
   listeners, map decoding and publication.
4. Keep the session alive and continuously drain its 128-slot `events`
   receiver (`tokio::sync::mpsc::Receiver<Event>`). A 32-entry FIFO reserve
   handles state and map deltas, polls and connection transitions when one
   datagram expands into many callbacks. Loss markers share this reserve
   with up to one trailing marker. Transient events can still drop at 128.
   The worker continues handling replies and reports a count in `Event::Lagged` as
   space becomes available. The host logs this count. Individual events
   can be lost, so poll again when a fresh state snapshot is essential. Dispatch `State` to the selected model's reducer, `MapData` to
   the map decoder, notifications to the event store, and `PollState` and
   `PollMap` to the model's polling methods. A connection schedules a map
   poll after five seconds. The first incoming request can precede the
   `CloudConnected` event, matching the original callback ordering.
5. Clone `session.client` for producers. Pass the method, JSON parameters
   (an empty array for no arguments) and `Options` to `command`. Automatic
   routing prefers cloud. Use `Interface::Local` or `Interface::Cloud` to pin
   a command. For an `Unknown` event, inspect the original request and use
   `reply(id, Ok(result))` or `reply(id, Err(error))` only when appropriate.
   Standard methods already have their vendor-specific ACK or silence.
6. Await `session.shutdown()` to release both sockets and close queued and
   pending calls. Dropping the owner aborts the worker. Client clones do
   not keep the session alive.

## Compatibility details

- The 64-slot command channel feeds up to 64 queued and pending calls
  combined. Excess calls return `Error::Busy`. Transport failures for
  `miIO.config_router` redact the password in the diagnostic command.
  This differs from the original timeout message that includes all parameters.
- Local commands serialize. Stamp validity ends at 120 seconds. The initial
  handshake repeats every 300 ms until a positive empty response. Submission
  before a valid stamp can exhaust retries immediately, as in RetryWrapper.
  Wait for `LocalReady` when startup ordering requires it.
- The retry option is an initial counter. With the default, the first failure
  sets it to zero. Counts 10 through 100 in steps of ten refresh the token
  and request another handshake. A newly forced handshake waits indefinitely
  for a positive empty packet or session shutdown. Continuous command timeouts
  with successful handshakes surrender on attempt 103. Firmware errors end
  the request immediately. Local IDs retain the original clock rounding and
  possible same-tick reuse.
- Cloud calls overlap. Each timeout disconnects cloud for subsequent calls
  without replaying the timed-out command or flushing other pending IDs.
  The next valid packet reconnects. Ordinary timeouts are 500 ms local and
  2 seconds cloud. Viomi defaults to 3 seconds on both, including the
  original behavior where an explicit shorter timeout wins.
- The Rust protocol codec rejects malformed frames before peer or stamp
  changes. JavaScript sometimes treats decoding failures as empty packets.
  Replies complete on UDP send, including falsey results. The JavaScript
  promise for a reply can stay unsettled. Cloud ID rollover skips live IDs.
- Config defaults to loopback even outside embedded mode. Nonstandard key
  lengths and missing keys require caller handling. Upload cache busters use
  monotonic elapsed nanoseconds. Bad body lengths return HTTP 400. Missing
  or oversized lengths and timeouts request connection closure. The router
  does not destroy the underlying TCP socket or write raw debug captures.
- The MiIO layer stops at model events and wire commands. The vendor adapters
  and live session below connect them to the robot API. Embedded network
  status still requires host input. No physical device behavior has been verified.

## Verification

Run in `rust/drivers` with the original backend dependencies available for Node.

```sh
cargo fmt --check
cargo build --locked
cargo test --locked
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo doc --locked --no-deps
node --test ../../backend/test/lib/miio/MiioSocket_test.js
node tests/events.cjs --check
cargo test --locked --manifest-path ../protocols/Cargo.toml --test packets
cargo test --locked --manifest-path ../robot/Cargo.toml registry::
```

The upstream MiioSocket test maps to `generates_message_ids_correctly`.
`tests/events.cjs` calls the original cloud handlers on synthetic inputs and
compares against `events.json`. The Rust session test sends all 82 cases over
encrypted loopback UDP and checks both callbacks and responses. Separate tests
compare captured JavaScript datagrams byte for byte, exercise timeout and
handshake behavior and test the HTTP routers in memory.

## Roborock

Use `valetudo_drivers::roborock::Roborock` for all 15 models in
`backend/lib/robots/roborock/index.js`. This is an asynchronous vendor
adapter. The live session implements the synchronous robot trait for it.

### Ownership and events

1. Select the registry model and bind a MiIO session as above. Construct
   `Roborock::new(session.client.clone(), embedded)?` using the same embedded
   flag. Keep a single owner for the adapter. The MiIO worker continues to
   receive firmware replies independently of this owner.
2. Read `profile().identity()`, `capabilities()`, and `properties(read)`.
   The read callback supplies firmware text from the owner's snapshot.
   `device_paths(reserve_exists)` returns the two original path choices
   without opening them. Set `low_memory` for the slower active map cadence.
   The default DND offset follows the local clock. To override it, supply
   `timezone_offset` in minutes west of UTC.
3. Await `driver.next_event(&mut session.events)` in the owner's select
   loop alongside uploads and commands. For each returned event await
   `driver.handle(event)` to completion. A returned event belongs to the
   caller, including readiness, connection changes and unrecognized messages.
   End the loop when the receiver closes. The wait incorporates map polling
   and camera deadlines. If handling those timers separately, use
   `next_map_poll()` and `poll_map()`. A session connection requests a map
   after five seconds. Use `poll_state()` for initial or explicit refresh.
4. Forward each `miio::Upload` from `upload_router` through a bounded channel
   to `driver.upload(upload)`. Raw RR fixtures can use `parse_map(bytes)`.
   The original default geometry is bundled in `src/roborock/default_map.json`.
   The oracle checks it against the original with only the run-specific nonce
   removed. Each parsed map receives its own UUID.
5. Drain `driver.drain_updates()` after each event, upload and command,
   including rejected operations that completed an earlier state read.
   Publish `attributes()` for `Update::Attributes`, `map()` for `Update::Map`
   and `state()` for either if full state is needed. Use `map_revision()`
   to detect new map publications. Forward error, bin, pending-map and
   consumable notifications to the event store. `Processed` carries the
   event ID to clear. Handle command errors independently so one failure
   does not stop event processing.
6. Drop the adapter and await `session.shutdown()`. The adapter never
   starts the HTTP service or changes the model selected by the app.

### Calling capabilities

`execute(capability, operation, &args).await` uses the case-sensitive
registered capability name, the original method name and a JSON array of
positional arguments. Pass validated Valetudo entities, including coordinates
in centimetres and segment objects with an `id` field. HTTP request validation
and conversion to those entities belong to the router. Void methods return
JSON null. Methods that originally returned the firmware reply retain it.
`Error::Transport(miio::Error::Firmware { message, response })` preserves
firmware errors. An unsuccessful map reset returns `Error::ResetFailed`.

| Capability | Method | Arguments |
| --- | --- | --- |
| BasicControlCapability | start | `[]` |
| FanSpeedControlCapability | selectPreset | `["medium"]` |
| MapSegmentationCapability | executeSegmentAction | `[[{"id":"17"}],{"iterations":2,"customOrder":true}]` |
| MapSegmentEditCapability | splitSegment | `[{"id":"17"},{"x":200,"y":250},{"x":300,"y":350}]` |
| MapSegmentRenameCapability | renameSegment | `[{"id":"17"},"Kitchen"]` |
| HighResolutionManualControlCapability | manualControl | `[{"angle":30,"velocity":0.5}]` |
| ConsumableMonitoringCapability | resetConsumable | `["brush","main"]` |

The model determines the valid presets, dock consumables, quirks, carpet
lift value, remote velocity limit, segmentation and map storage protocol.
Use `getProperties`, `getPresets` and `getQuirks` for discovery where supported.
The separate `ManualControl::discrete` translates the older exported
controller. No current model registers it.

### Host boundaries and differences

- For embedded Wi-Fi, set `driver.wifi` to `Some(wifi::Wifi::new(link, scan))`.
  Provide a link snapshot with addresses and a cancellable scan future.
  Use `Wifi::asynchronous(link, scan)` when obtaining the link also requires
  I/O. Call `wifi.status().await` with either provider. The application’s
  opt-in `linuxWifi` provider runs `iw dev wlan0 link`, `ip addr show` and
  `iw dev wlan0 scan`.
  No host command is launched by this crate. The parser limits its input
  to 128 KiB minus one byte. The provider should bound the data collected
  before returning it. JavaScript discards whole chunks that exceed the limit.
- The S8 camera takes a `camera::CameraHost` via `set_camera_host`.
  Check application opt-in and availability before `camera().subscribe()`.
  Feed playing, failure and datagram callbacks into the camera. The host owns
  the process, receiver and installation state. Camera methods do no direct
  device or file I/O. The subscriber queue uses one buffered packet and a
  limit of 384 consecutive blocked writes. This approximates Node socket
  backpressure. During live session binding a host that returns true from
  `independent()` transfers the camera to the session video loop. Use
  `LiveRobot::subscribe_camera` and `uninstall_camera` for that source.
  A host supplying `take_playback()` sends once on PLAYING and closes
  on exit. Dropping the receiver requests termination. The [application
  supervisor](../app/src/duststreamer.rs) owns the process.
- Operations on the same driver serialize. Multiple immediate poll requests
  before the owner runs the timer share a deadline. JS can queue separate
  polls and overlap asynchronous calls. Invalid entity shapes can return
  explicit validation errors instead of JS exceptions or coerced values.
  Diagnostic log output and embedded startup logging are outside this crate.
- `tests/roborock.cjs` bypasses the transport constructor, supplies synthetic
  firmware and records actual JS calls and results. It runs only for fixture
  comparison. Rust tests use the committed data over encrypted loopback.
  The comparison checks statistics timestamp format separately and sorts
  concurrently fetched quirks by ID. The map sequence compares metadata,
  segment names and command order. The protocol crate checks full geometry.

Run these additional comparisons from `rust/drivers`.

```sh
node tests/roborock.cjs --check
node --test ../../backend/test/lib/robots/roborock/*_test.js ../../backend/test/lib/robots/common/linuxCapabilities/LinuxWifi*_test.js
cargo test --locked --offline --test session roborock::
cargo test --locked --offline --target-dir "$PWD/target" --manifest-path ../protocols/Cargo.toml --test maps roborock_maps
```

## Dreame and Mova

The Dreame module covers the 31 registered MiOT implementations. The robot
registry supplies identity, detection, registration order, capability properties,
presets and quirk descriptions. The driver adds the firmware details below.

| Original under backend/lib/robots/dreame | Rust under src/dreame |
| --- | --- |
| DreameMiotHelper and model constructors | mod.rs and models.json |
| DreameValetudoRobot, 1C, Gen2, Mop and model reducers | state.rs and errors.json |
| Map preprocessing, map polling and map edits | map.rs and valetudo_protocols::maps::dreame |
| Basic, targeted, dock, manual, image and Wi-Fi commands | commands.rs |
| Settings, packed AI flags and versioned controls | settings.rs |
| Consumables, statistics, voice packs and DND | reports.rs |
| DreameQuirkFactory | quirks.rs |

### Integration

1. Select the implementation with `miio::Model::select`. Supply the device ID
   and separate local and cloud keys to `miio::Config`. The MiOT DID comes from
   this config. The driver never reads device files. `device_paths()` describes
   the configuration, token and optional separate key locations. The usual
   cloud key comes from device.conf when there is no separate key.
2. Bind the MiIO session and construct
   `Dreame::new(session.client.clone(), embedded)?`. Set `low_memory` from
   the host and, for embedded systems, inject the optional Wi-Fi provider.
   Pass an offline file reader to `properties` for firmware metadata.
3. In the owner's event loop, wait on `driver.next_event(&mut session.events)`.
   Hand each returned event to `driver.handle(event).await`. Forward unconsumed
   transport events to the session owner. Keep servicing this loop during
   manual control for the 700 ms heartbeat. The transport schedules the
   connection poll. Active state changes and successful map edits request
   immediate polls. Poll state on the application's normal cadence.
4. Forward `miio::Upload` from `miio::upload_router` through the owner queue
   to `driver.upload(&upload.data)`. Dreame ignores the path and query. A
   successful replacement returns true. Multi-map manifests, bzip backups
   and compressed P-frames leave the previous map in place. An I-frame can
   also arrive in an action reply or a Gen2 property push.
5. Use `driver.execute(name, method, &args).await` with the registered
   capability name and an array of positional arguments. For example,
   `execute("MapSegmentationCapability", "executeSegmentAction",
   &json!([[{"id":"2"},{"id":"5"}],{"iterations":2}]))` uses the current
   raw fan and water values. An empty array supplies no arguments. The
   exported Gen2 discrete controller is accessible via `discrete_manual`
   and stays outside model registration, as in the source.
6. After each operation, drain `driver.drain_updates()` and publish attributes,
   maps and application events. `Processed` carries the existing event ID.
   The state accessors borrow the current snapshots. `map_revision()`
   increments on publication, including reset. Keep a single mutable owner
   across read-modify-write sequences and await `session.shutdown()` on exit.
7. Inject a `dreame::CameraHost` through `set_camera_host` for Duststreamer.
   The camera shares the existing stream manager with Roborock and uses
   model-specific arguments. The host controls process lifetime, opt-in,
   authorized subscriptions and UDP input. Supply an opener to
   `obstacle_image` for image streams. The driver checks the original image
   path pattern before calling it. Neither API starts a process or opens a
   device file on its own.

### Compatibility and verification

- The 1C uses its own service numbers, action inputs, charging rules and
  zone serialization. Mop robots read packed water settings before reducing
  other properties. New models use high-resolution water values, some with
  a different room ordering convention. Post-write delays are 0, 100 or
  300 ms. Manual motion and automatic corrective writes enter the MiIO
  queue without waiting for an ACK.
- Startup retries on Gen4 use the first 90 seconds of driver lifetime.
  Immediate polls may coalesce before the event loop runs. Map polling
  schedules the next interval even on failure. Unexpected map errors are
  returned for caller logging. A disconnected dummycloud and firmware
  user ACK timeout are expected. Unknown or malformed inputs can produce
  explicit Rust errors where JavaScript would coerce or throw.
- The offline oracle runs the original constructors, reducers and methods
  with in-memory firmware responses. It bypasses the network constructor
  and skips the JS settling delays. Rust replay checks encrypted datagrams,
  status changes, return values, events and map metadata. Quirks are sorted
  for comparison because reads overlap. The replay checks timestamp format
  and random nonce range separately. Geometry uses the protocol fixtures.
- `node tests/dreame.cjs --check` compares the recorded vectors and model
  declarations. Running without `--check` regenerates them from the original
  source. Only Rust and the bundled data are used at runtime.

Run from rust/drivers.

```sh
cargo fmt --check
cargo build --offline --locked
cargo clippy --offline --locked --all-targets -- -D warnings
cargo test --offline --locked
node tests/dreame.cjs --check
node --test ../../backend/test/lib/robots/dreame/*_test.js
cargo test --offline --locked --target-dir "$PWD/target" --manifest-path ../protocols/Cargo.toml --test maps dreame
cargo test --offline --locked --target-dir "$PWD/target" --manifest-path ../robot/Cargo.toml registry::
```

## Viomi and 3irobotix

The adapter lives in `valetudo_drivers::viomi`. V6 has both cleaning route
and voice pack controls. V7 has the route control, V8 has the voice pack
control, and the registry selects V8 for the V9 firmware identifier.

| Original under backend/lib | Rust entry points |
| --- | --- |
| robots/viomi/ViomiV6, V7 and V8 constructors | `Viomi::new`, `with_presets`, `profile`, `capabilities`, `properties` |
| ViomiValetudoRobot.pollState, parseAndUpdateState | `poll_state`, `apply`, `attributes`, `state` |
| onIncomingCloudMessage, core/ValetudoRobot subscriptions | MiIO session dispatch, `handle`, `drain_updates` |
| ViomiValetudoRobot.executeMapPoll, core/ValetudoRobot.pollMap | `next_event`, `next_map_poll`, `poll_map` |
| ThreeIRobotixMapParser.PREPROCESS and PARSE | `upload` for compressed data, `parse_map` for inflated data, both use the protocols crate |
| CONVERT_TO_THREEIROBOTIX_COORDINATES | `threeirobotix::Geometry::to_vendor` |
| Viomi capabilities, ViomiQuirkFactory, inherited map getters | `execute` with the registered capability name, original method and JSON positional arguments |

### Ownership and publication

1. Select a model with `miio::Model::select`, bind a session and construct
   `Viomi::new(session.client.clone(), embedded)?`. Keep a single mutable
   owner for the adapter. Use `Viomi::with_presets` for constructor-level
   fan or water tables. Registry descriptors describe stock models.
   Read live preset names through `execute` with `getPresets`.
2. For embedded use, supply the host's memory flag in `low_memory` and
   a `wifi::Wifi` provider in `wifi`. Use `device_paths()` to identify the
   two MiIO paths. Supply an OS release snapshot to `properties` through
   its callback and pass the optional `Viomi::CARPET_CONFIG_PATH` snapshot
   to `load_carpet_config`. The adapter never opens device files.
3. Select on `driver.next_event(&mut session.events)`, uploads and
   application commands. Pass each returned event to `driver.handle(event)`.
   A returned `Some(event)` belongs to the session owner. Route FDS
   `upload.data` to `driver.upload(&upload.data)`. Call `poll_state` on
   application refreshes. The session requests the first map five seconds
   after cloud connection. Immediate requests are queued and serviced in
   the owner loop. A long-running capability can delay the next poll.
4. Use `driver.execute("BasicControlCapability", "start", &json!([])).await`
   and the same positional convention for other methods. Missing arguments
   and malformed replies can produce Rust validation errors where JavaScript
   throws or coerces a value. A room edit returning `["fail"]` yields
   `Error::Firmware`. MiIO error packets arrive as `Error::Transport` with
   `miio::Error::Firmware`. Map decoding errors are returned for logging and
   leave the published map intact.
5. Drain `driver.drain_updates()` after each operation, including errors.
   Publish the state change and the corresponding attribute or map change
   for `Update::Attributes` and `Update::Map`. Forward `ErrorState` and
   `ConsumableDepleted` to the event store. The latter uses the event ID
   `consumable_depleted_{kind}_{sub_type}`. Viomi raises depletion on reads
   and does not mark events processed during reset. Await `session.shutdown()`
   when the owner stops.

### Observed behavior

- A known operation can resume after pause. Returning clears it. Stopping
  during cleaning uses the rectangular-zone stop command. Water and fan
  presets share `set_suction`. Partial battery updates retain the old flag.
  Advisory error codes do not replace the run state with a dock/return state.
- Regular maps supersede temporary maps until reset. Each accepted upload
  gets a UUID and advances the revision. Empty maps and stale temporary
  uploads produce `Ok(false)`. Both vendor axes use half the map width as
  their origin offset. A map with fractional entity coordinates is rejected.
- Map requests use the cloud interface and a two-second timeout. Join,
  split and rename allow five seconds. Join and split request another map
  even on failure. Successful active polls run every two seconds with
  three cooldown polls. Low memory and very large maps each double this
  interval. Idle and failed requests retry in 60 and 30 seconds respectively.
- Route changes wait six seconds. Persistent-map writes poll every 100 ms
  for up to ten seconds, ignoring an unconfirmed state at expiry. The adapter
  propagates transport errors. Embedded Wi-Fi actions require an injected
  provider for link and scan data. Hardware has not been exercised.

### Offline checks

`tests/viomi.cjs` executes the original classes with in-memory responses,
bypassing network startup, host probes and sleep calls. Use `--check` to
compare the checked-in oracle. Omitting that option regenerates only
`tests/viomi.json`. Rust replay uses encrypted loopback peers for 232
steps plus the optional custom preset case. Quirk reads may complete in
either order. UUIDs and statistics timestamps are checked separately.

The seven upstream ThreeIRobotixMapParser tests map to the protocols
test `threeirobotix_maps`. The driver replay checks publication order and
metadata as well as segment and restriction views. Other driver tests
cover FDS routing, corrupt data, cooldown, low memory, host snapshots,
firmware rejections and timeouts. Node is only needed for comparisons.

Run from rust/drivers.

```sh
cargo fmt --check
cargo build --offline --locked
cargo test --offline --locked
cargo clippy --offline --locked --all-targets --all-features -- -D warnings
cargo doc --offline --locked --no-deps
node tests/viomi.cjs --check
node tests/events.cjs --check
node --test ../../backend/test/lib/robots/3irobotix/*_test.js ../../backend/test/lib/miio/MiioSocket_test.js
cargo test --offline --locked --target-dir "$PWD/target" --manifest-path ../protocols/Cargo.toml --test maps threeirobotix
cargo test --offline --locked --target-dir "$PWD/target" --manifest-path ../protocols/Cargo.toml --test packets
cargo test --offline --locked --target-dir "$PWD/target" --manifest-path ../robot/Cargo.toml registry::
```

# Midea MSmart and B8

This adapter supports the registry's Eureka E20 Plus, E20 Evo Plus, J12
Ultra, J15 Ultra, J15 Pro Ultra and J15 Max Ultra. The firmware opens
connections to the driver's local servers. The external MQTT integration
is a separate service.

| Original under backend/lib | Rust implementation |
| --- | --- |
| utils/DummyCloudTLSManager | `msmart::local_tls` issues cached RSA certificates by SNI |
| msmart/MSmartDummycloud | `msmart::Session`, `Client::send`, `Client::request`, `msmart::ota_routes` |
| msmart/MSmartPacket, BEightParser and dtos | `valetudo_protocols::msmart::Packet` and its `parse` method |
| msmart/MSmartProvisioningPacket, MideaWifiConfigurationCapability | `valetudo_protocols::msmart::Provisioning` and `msmart::provision` |
| robots/midea/MideaValetudoRobot, E20 and Modern subclasses | `midea::Midea`, `apply`, `poll_state`, `handle`, `drain_updates` |
| MideaMapParser and MideaMapHacksProvider | `valetudo_protocols::maps::midea::Map`, `upload`, `poll_map`, `RoomStore` |
| Midea capability classes, MideaQuirkFactory | `execute` in commands.rs, settings.rs, edits.rs, host.rs and quirks.rs |

## Backend integration

1. Pass the host's local CA PEM and signing key PEM to
   `msmart::local_tls`, or provide a rustls server configuration. Use
   `msmart::Registration::generate()` for a separate disposable client
   identity. Registration returns its PEM pair to firmware. Never use
   the signing key or a host identity as the registration key.
2. Call `msmart::Config::local(tls, registration)`. The defaults are
   127.0.13.37 on TLS MQTT port 8883 and HTTPS port 443. Both addresses
   must be loopback. Use 127.0.0.1 and port zero for disposable peers.
   Await `msmart::Session::bind(config)`. Merge `msmart::ota_routes()`
   into the primary HTTP server separately.
3. Construct `Midea::new(session.client.clone(), implementation, embedded, &info)`.
   For embedded auto selection pass a registry DeviceInfo snapshot with
   the SN8 file. Supply /etc/version.conf through `properties`. Set
   `low_memory` from the host. Pass a Unix PathBuf for
   /oem/slam/room_cfg02.settings or an implementation of `RoomStore` to
   `set_room_store`. The file implementation preserves ownership and mode
   and replaces the document atomically. `set_rooms` accepts an already
   projected room dictionary for replay.
4. Drive `robot.next_event(&mut session.events).await`, then await
   `robot.handle(event)`. Forward returned connection diagnostics, tracking
   and unhandled packets as appropriate. Log errors and keep driving the
   loop so failed map polls retry. Dispatch `execute(name, method, &args)`
   using the original capability names and a positional array. Drain
   updates after both events and commands, including partially completed
   operations. Publish attributes and maps and raise error or missing
   resource events. The robot exposes state, map and map revision snapshots.
5. Provide Wi-Fi snapshots through `wifi`, set a speaker callback for
   the original mp3aplay test sound, and call `check_resources` with a
   host file-existence provider. The driver defaults to 127.0.0.1 port 9999.
   Set `provisioning_address` to `Some(peer)` for a specific endpoint or
   `None` to disable provisioning. The [application fixture](../BACKEND.md#using-the-embedded-path)
   disables it unless a loopback peer is supplied.
   Use `obstacle_image` with a host stream opener.
   After host opt-in, install a CameraHost with `set_camera_host` and use
   `camera()` for subscriptions, datagrams and lifecycle callbacks.
   Drop the adapter and await `session.shutdown()` on exit.

## Wire and timing behavior

- Requests use discovered device, map and AI down topics, QoS 0, UUID
  nonces and one FIFO queue. The default response deadline is five seconds.
  A corrupt matching frame fails immediately. Unknown or late nonces enter
  the event path. Cancellation releases the slot. The queue includes
  asynchronous volume settings and water-grade corrections. The queue
  holds 64 waiting requests. Foreground sends wait for space. Detached
  volume commands return a busy error when full and automatic water
  corrections are best effort. Individual controls are sent once to
  avoid replaying a successful action.
- Each connection schedules a map poll in 3.5 seconds. The J12 sends
  an unacknowledged map start object. The E20 reads big-endian dock
  coordinates. The Max additionally fetches active segments. Updates
  coalesce for 200 ms and empty maps are withheld. Active polling uses
  two seconds with three cooldown polls and doubles for each of low
  memory and huge maps. Idle and error delays are 60 and 30 seconds.
- The E20 distinguishes state 12 at full charge, retains fixed room
  slots and ignores map reload timeouts on rename. The modern operation
  preset acknowledgement updates dock status, matching the upstream
  optimistic update. The next telemetry frame supplies the actual mode.
- The MQTT listener implements the local firmware subset of MQTT 3.1.1.
  It does not provide persistent broker sessions, general client fanout
  or retained messages. It routes to the latest subscription per target.
  Input is bounded at 16 MiB per frame or HTTP body and 128 queued
  firmware events. An overloaded peer gets HTTP 503 or an MQTT disconnect.
  Invalid hex, binary lengths and out-of-range geometry can be rejected
  more strictly than JavaScript. Long capability calls may defer timer
  and event processing. The network tasks keep accepting replies.
- The app, clock setup, device file discovery and real host processes
  remain outside this crate. The original unregistered manual control
  class is absent from all six profiles. No hardware was used.

## Comparison tests

`tests/midea.cjs --check` runs original constructors and capabilities with
network setup and sleeps disabled. It compares six model state traces,
140 error mappings and 314 command steps including 50 expected failures.
Omitting `--check` regenerates tests/midea.json, tests/midea-wire.json and
src/midea/errors.json from the originals. The Rust replay checks 368
outbound messages over TLS, using original packet bytes and replies.
It normalizes statistics timestamps and quirk order. The protocol tests
map to the original BEightParser, MSmartPacket and MSmartProvisioningPacket
tests. The driver also consumes the existing B8 and incremental map fixtures.

Run from rust/drivers.

```sh
cargo fmt --check
cargo build --offline --locked
cargo test --offline --locked
cargo clippy --offline --locked --all-targets --all-features -- -D warnings
cargo doc --offline --locked --no-deps
node tests/midea.cjs --check
node --test ../../backend/test/lib/msmart/*_test.js
cargo test --offline --locked --target-dir "$PWD/target" --manifest-path ../protocols/Cargo.toml --test packets
cargo test --offline --locked --target-dir "$PWD/target" --manifest-path ../protocols/Cargo.toml --test maps midea
cargo test --offline --locked --target-dir "$PWD/target" --manifest-path ../robot/Cargo.toml registry::
```

The item verification passed with 79 driver tests including 20 Midea tests,
32 original Node tests, six protocol packet tests, the incremental map test
and three registry tests. Formatting, build, Clippy with warnings denied and
documentation passed. The event, Roborock, Dreame and Viomi comparison
scripts also passed with `--check`.
