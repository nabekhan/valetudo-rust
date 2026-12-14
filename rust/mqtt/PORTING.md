# MQTT and Home Assistant

## Selecting families

This crate forwards the `roborock`, `dreame`, `viomi`, `midea` and `simulator` features to the robot registry. The default includes all five. A vendor-only build can use `cargo test --locked --no-default-features --features viomi` to check capability selection without the simulator. Downstream applications should disable default features on both crates and forward the same selection to each. Cargo unifies features across dependencies.

The Rust controller drives a persistent MQTT 3.1.1 session for one selected robot. The standalone application starts with automation disabled. The MSmart broker in the drivers crate serves a different purpose.

| Original source under backend/lib/mqtt | Rust implementation | Verification |
|---|---|---|
| MqttController | Controller, Session, connection.rs, tls.rs | TCP, TLS and mutual TLS round trips, tests/lifecycle.rs |
| handles/RobotMqttHandle, HandleMappings, homie | Topics::select, observe_status, metadata and subscriptions | original_topics_and_discovery, all 56 registry profiles in both registration modes |
| capabilities, handles/PropertyMqttHandle | Topics::command, Controller::complete, app/src/runtime.rs | every_subscription_routes_to_a_mock_operation, tests/broker.rs in the app |
| homeassistant, status | Topics::discovery, readings and capability_readings | reference.cjs, wire.cjs, mqtt_lifecycle.py |
| handles/ValetudoEventsNodeMqttHandle | Topics::event_readings, Controller::publish_events | event_changes_reach_broker_and_successful_interaction_clears_retained_state |
| handles/MapNodeMqttHandle | Session::refresh_map, state::segments and maps | PNG CRC, decoded map comparison to HTTP, slow broker test |

## Integration

Use one Controller per runtime. Call sync from a Tokio runtime at startup, when notified() resolves, after configuration or attribute changes, and periodically. The app uses a one-second fallback tick. Firmware polls, segment validation and capability getters may block, so the live adapter calls sync on a blocking worker. The transport and map compressor run independently. Full refresh runs on connection and every 30 seconds. A successful setter schedules a targeted readback.

Dispatch each returned Command as a PUT using its path and body, then call complete(command, success) in order. Only successful robot commands produce a nonretained echo. The original event setter catches interaction failures, so its echo indicates receipt. Event store notifications call publish_events directly to avoid polling consumables recursively. The app exposes status through GET /api/v2/mqtt/status. Await shutdown before replacing the runtime.

For a disposable broker, GET /api/v2/valetudo/config/interfaces/mqtt, set enabled, connection.host and connection.port, and PUT the full object back. By default the app accepts only literal loopback addresses and requires an explicit PEM CA for verified TLS. Start with VALETUDO_ALLOW_REMOTE_MQTT=1 to permit IP addresses and DNS names, including localhost. Test fixtures always remain loopback-only. Outside fixtures this enables outbound connections to the broker selected by configuration or the HTTP API. Use connection.tls.enabled for verified TLS with native roots or a PEM CA in connection.tls.ca. Client certificates and keys are PEM strings. Only an explicit ignoreCertificateErrors setting on loopback skips broker identity checks. The TLS handshake signature is still checked. The tests generate fresh certificates and use synthetic logins.

## Behavior and limits

- The original emits separate subscriptions. Rust batches exact QoS 1 filters and checks each grant. A denied filter disables the corresponding handler and attached discovery component. Other grants remain usable. A malformed grant count triggers alert and a retry after three seconds. Missing acknowledgement progress for 30 seconds triggers reconnect. The host waits for declaration PUBACKs before advertising ready.
- Reconnection keeps the client ID, subscribes again and republishes the latest snapshot. The session buffers up to 64 nonretained commands during initialization. QoS 1 permits duplicates. Commands and publication history are not persisted across process restarts.
- A clean close removes granted filters and publishes init, disconnected, lost, disconnected. The final lost transition informs Home Assistant. Teardown is bounded to 1.5 seconds. A broker that cannot confirm removal may retain stale filters. Unknown topics and retained commands are discarded.
- Sent statistics count accepted publications, including queued shutdown messages. They use UTF-16 code units for text and bytes for binary maps. Incoming byte totals use MQTT remaining length. A plain socket EOF marks the connection lost without adding a client error. Disconnects count intentional closes. For a ready or alerted session, the shutdown task publishes retained `init` before unsubscribing even when an unacknowledged map fills the telemetry budget. As in MqttController.js, clean teardown finishes with `disconnected`, `lost`, `disconnected`. The existing 1.5-second deadline still bounds the entire exchange.
- The original map node overrides QoS, but its publishing children use the default QoS 1. The original wire test verifies this. Rust compresses once per map revision and uses the same bytes in the PNG zTXt chunk. The compressed byte stream can differ from Node zlib. Newer revisions can supersede work. A buffered writer batches pixel-array tokens before zlib. Dropping the map receiver on disconnect or shutdown cancels the job at the next batch, so Tokio need not wait for a discarded map to finish compressing. The queue checks a 1 MiB budget including unacknowledged publications and permits one large message to cross it. Packet limits are 256 KiB incoming and 8 MiB outgoing.
- Snapshot sampling can coalesce intermediate changes. Status nodes are registered from observed attributes. The original mock changes fields in place without notifying its lazy subscribers. A fresh original mock can therefore omit Homie status and HA vacuum state even after a successful START. The Rust simulator publishes those snapshots. Both behaviors are checked by mqtt_lifecycle.py --original.
- A slow firmware call can delay command dispatch. Tests use synthetic peers only. No live Home Assistant instance, external broker or hardware was used.

## Verification

Run from the checkout root with the existing build dependencies. The original has no dedicated MQTT test suite. reference.cjs --check compares the unchanged simulator declarations, 427 nonbinary publications including 42 discovery documents, and 22 subscriptions. The event payload is checked separately because IDs vary. wire.cjs runs the original controller against a local broker and intentionally denies one filter. The resulting upstream warning is expected.

```sh
for crate in mqtt app; do
    (
        cd "rust/$crate" &&
        cargo fmt --check &&
        cargo build --locked --offline &&
        cargo test --locked --offline &&
        cargo clippy --locked --offline --all-targets --all-features -- -D warnings
    ) || exit 1
done
cargo doc --manifest-path rust/mqtt/Cargo.toml --no-deps --locked --offline
node rust/mqtt/tests/reference.cjs --check
node rust/mqtt/tests/wire.cjs
python3 -B rust/checks/mqtt_smoke.py
python3 -B rust/checks/mqtt_lifecycle.py --original
```

The local MQTT suite passed 26 tests, including broker permission checks and a Home Assistant vacuum command over TLS with localhost DNS and SNI.

A broker can close immediately after sending a command. On poll failure
rumqttc may still hold decoded publications. Drain them once under the
ready session's grants before reconnecting. Discard commands awaiting
authorization on disconnect. The paired replay in checks/traces.py covers
a partial grant, retained command, final command before EOF, session
resumption, new grant and explicit disable.
