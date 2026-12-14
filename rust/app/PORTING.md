# Standalone robot runtime

The [local package](../PACKAGING.md) embeds the Rust browser in a single
native executable. Run `sh rust/app/package.sh` from the root after setting
the tool and cache paths in that guide. Start `rust/app/target/dist/valetudo`
for the combined simulator. For an ordinary development build, run the
following with temporary settings.

```sh
env -u VALETUDO_SERVICE_FIXTURE -u VALETUDO_CONFIG_PATH PORT=8080 cargo run --locked --offline --manifest-path rust/app/Cargo.toml
```

The main listener binds to 127.0.0.1. PORT overrides webserver.port, and zero requests an ephemeral port. The default simulator uses 8080. A development build serves rust/browser/target/assets when built. Set VALETUDO_ASSETS to an existing public directory with index.html to override either build. For the original browser use `VALETUDO_ASSETS="$PWD/frontend/build"` from the repository root.

## Selecting a vendor

Use disposable settings and synthetic peers. The executable reads VALETUDO_CONFIG_PATH at startup and again on simulated restart. Set embedded to false and robot.implementation to the exact class name from [the model registry](../robot/src/profiles.json). The class selects the transport. Standalone startup rejects embedded mode, auto, unknown names, invalid settings and transport mismatches. It leaves the supplied file unchanged. Successful settings writes through the API persist the merged configuration, including any private transport inputs. The executable rejects a settings file or its save directory under the public asset root. Static requests also check that the resolved asset, including a directory index, stays inside that root. Use a dedicated trusted directory. These checks assume the asset tree stays unchanged while serving and do not detect hard links.

* MockValetudoRobot takes an empty implementationSpecificConfig. It starts with the original mock events. Vendor sessions start with an empty event store.
* Roborock, Dreame and Viomi use MiIO. Supply deviceId, localSecret, cloudSecret and localPort under robot.implementationSpecificConfig. The ID is a nonzero signed or unsigned 32-bit decimal value. Negative IDs use the original unsigned cast. Each synthetic secret is exactly 16 printable ASCII bytes or 32 hex digits. Zero keys are rejected. The peer's UDP localPort is mandatory so the application never guesses which local service to contact.
* The IPv4 fields ip, dummycloudIp and dummycloudBindIp default to 127.0.0.1. All must be loopback. The two cloud addresses must match. cloudPort defaults to 8053 UDP and uploadPort to 8079 TCP. Zero requests an OS-assigned listener. The app advertises the resulting addresses through signed /gslb responses, _otc.info and FDS upload URLs. An explicit mapUploadUrlPrefix must exactly match the fixed local HTTP upload origin.
* Midea uses MSmart. Supply mqttPort, httpsPort, caPem and keyPem under robot.implementationSpecificConfig. Both listeners use 127.0.0.1 and accept zero for ephemeral ports. Supply a disposable signing CA and its matching PEM key as strings. The broker and HTTPS service use per-SNI certificates, and registration generates a separate disposable client identity. See [the J12 test](src/tests/msmart.rs) for an in-memory example.
* The optional automation broker in the top-level mqtt settings is separate from MSmart. Use a literal loopback IP and a nonzero port. TLS verifies the broker against explicit CA data by default. The upstream ignoreCertificateErrors setting is available only on literal loopback addresses. It disables broker identity verification. Use VALETUDO_HUMAN_READABLE_SYSTEM_ID to distinguish multiple fixtures of one model. The fallback uses the implementation name and never collects host network identifiers.

The [process smoke test](../checks/live_smoke.py) creates a peer, passes its port through temporary settings, checks the handshake and releases the listeners. The [Rust tests](src/tests.rs) demonstrate bidirectional traffic. A successful bind reports listener readiness. Firmware availability still depends on the peer.

## Embedded service fixture

The standalone process never advertises services, probes a gateway or sends NTP traffic. The API still stores those settings. To exercise embedded branches, supply an embedded configuration and a JSON object in `VALETUDO_SERVICE_FIXTURE`. Without a `device` object only the explicit mock is accepted. See [the backend audit](../BACKEND.md) for automatic model detection from supplied data. Start a disposable instance from the repository root.

```sh
cargo build --offline --locked --manifest-path rust/app/Cargo.toml
(
  fixture_dir=$(mktemp -d rust/app/target/services.XXXXXX) || exit 1
  printf '%s\n' '{"embedded":true,"robot":{"implementation":"MockValetudoRobot"},"networkAdvertisement":{"enabled":true},"ntpClient":{"enabled":false,"server":"127.0.0.1","port":123,"interval":28800000,"timeout":10000}}' > "$fixture_dir/settings.json"
  VALETUDO_CONFIG_PATH="$fixture_dir/settings.json" VALETUDO_SERVICE_FIXTURE='{}' PORT=0 rust/app/target/debug/valetudo
)
```

The process prints its loopback HTTP address. Read `/api/v2/valetudo/log/content` for the UDP endpoints. Stop with Ctrl-C. The settings remain in the temporary build directory for inspection. The [service tests](src/tests/services.rs) create their own temporary directories, clients, clocks and ports.

| Optional fixture field | Behavior |
| --- | --- |
| `ssdpPort`, `mdnsPort` | UDP listeners on 127.0.0.1. Zero or omission selects ephemeral ports. Both need enabled network advertisement. |
| `bonjourPeer` | Receive unsolicited DNS-SD announcements and zero-TTL withdrawals. Query replies always go to the loopback requester. |
| `interfaceMac` | Six synthetic octets, such as `[2,0,0,0,0,1]`, for the UUID shared by SSDP and XML. Otherwise the local system identifier seeds it. |
| `ntpPeer` | The only permitted NTP endpoint. The configured server and port must match and NTP must be enabled. No DNS lookup occurs. |
| `gatewayPeer` | A local UDP echo endpoint for the 15-minute connection stabilizer. No peer means no probe. |
| `updatePeer` | HTTP release mirror on a literal IPv4 loopback socket. Without a peer, metadata requests fail locally. |
| `architecture` | `arm` by default, or `arm64`. Selects armv7 or aarch64 assets. |
| `totalMemory`, `rss` | Byte counts for diagnostics and the 250 ms RSS guard. Omitted counters use local measurements. A total below 300 MiB selects low-memory builds. |
| `capacity`, `available`, `temporary`, `shared`, `writable` | Synthetic storage in bytes. Default capacity is 512 MiB with all bytes available. Each staging location defaults to 64 MiB. The target defaults to writable. |
| `oomScoreAdj`, `priority` | Initial process controls in the disposable fixture. The adapter preserves scores above 666 and requests below-normal priority 10. |
| `phoenix` | Enables in-process recovery of the selected model. Defaults to false. |

The optional `device` object enables the vendor path with synthetic firmware observations. [vendor_smoke.py](../checks/vendor_smoke.py) is a complete executable example.

Peer values are IPv4 loopback socket addresses with nonzero ports. Supply the address of a disposable peer you started. A changed name or advertisement setting restarts the listeners. The manager checks the injected interface list every 30 seconds. The executable supplies only IPv4 localhost. The test adapter can also supply IPv6 records. The application uses unicast instead of joining multicast groups.

NTP starts after ten seconds. A saved NTP change resets retries and immediately cancels any outstanding exchange. The simulator adjusts only its own wall time. Poll delays and preset waits use monotonic time. Timer evaluation starts after one minute and checks the build timestamp and NTP status. The scheduler follows the original UTC cursor through drift and resets it on backward jumps or gaps over an hour.

A committed configuration change wakes the affected workers. The event store wakes MQTT separately so publishing an event cannot recursively poll consumables. Shutdown cancels timer jobs, pending NTP work and probes, withdraws records, closes streams and interrupts firmware requests. The five-second grace period covers driver and worker teardown together. Both the API and FDS listeners own their connection tasks. Each connection gets up to one second to drain at shutdown. A client waiting for a final response can therefore see EOF. During normal operation the HTTP header timeout is 60 seconds. JSON input has a separate 300-second deadline after headers, so slow headers can extend the total beyond Node's whole-request deadline. The input deadline does not apply to SSE output.

## Updating and recovering the simulator

Run `python3 -B rust/checks/updater_smoke.py` after building the app. It owns the release mirror, settings, simulated binaries and log. It removes the staging pathname before apply to verify descriptor ownership. It checks both restart modes and validates that no execute bits are set.

The mirror serves the original URL paths over HTTP. All connections go directly to the configured loopback socket. The allowed Host values are `api.github.com`, `github.com` and `raw.githubusercontent.com`. No DNS, proxy lookup or redirects occur. The stable entry point is `/repos/Hypfer/Valetudo/releases`. Nightly uses `/repos/Hypfer/valetudo-nightly-builds/branches/master` and files under `/Hypfer/valetudo-nightly-builds/master/`. Metadata is limited to 4 MiB per response and 15 seconds. Binary transfers are limited to the smaller of 40 MiB and the available fixture space, with a 120-second timeout.

Send a PUT to `/api/v2/updater` with `{"action":"check"}` and optionally `"force":true`. Poll `/api/v2/updater/state` until `busy` clears. Request `download` only in ApprovalPending and `apply` only in ApplyPending. The worker streams bytes in 16 KiB chunks, verifies SHA-256 from the open file, and allows ten monotonic minutes to confirm. A provider change, shutdown or timeout discards the staged file. Apply copies and rechecks it before atomically replacing a private, non-executable fixture file. No network input supplies a filesystem destination.

With Phoenix enabled, a successful apply or RSS above one third of total memory starts a fresh session on the same port. It retains the compiled version and PID. It restores the simulator's map nonce, pose, path and events, consumes the recovery files and raises an event. Static simulator layers regenerate locally. Vendor sessions restore the normalized map with a new nonce and start new transports. Outstanding movement and timer commands are never reissued. Optional `VALETUDO_PHOENIX_CYCLE_DATA` supplies the previous generation and history in upstream JSON format. A fourth restart in one minute ends the run with an error. With Phoenix disabled, updates cold-start a new session and excess RSS ends the run with an error.

The log route reads the same formatted records sent to live subscribers. Its global limit is 30 reads per 30 seconds. The default file lives in the private run directory. `VALETUDO_LOG_PATH` can select a new file beside disposable settings under the temporary directory. Existing paths are never opened for log content. A runtime log-level change lasts until restart. Diagnostics exclude private environment values and command-line arguments.

## Runtime mapping

| Original behavior | Rust path | Verification |
| --- | --- | --- |
| Valetudo and ValetudoRobotFactory select one implementation | Services::open_standalone, Selection, Application::bind, live::Session | All 56 registrations, invalid configurations and bind conflicts |
| WebServer installs authenticated model routes | http::router merges GSLB or OTA before middleware. MiIO uploads use a dedicated listener | Dynamic basic auth, signed discovery and FDS map readback |
| RobotRouter refreshes state and attributes, serves the cached map, and streams updates | Server::robot_request, consume_updates and Streams::publish | Encrypted pushes, explicit polls, cached map, SSE and firmware error tests |
| Event handlers wait for the robot | Services::prepare_interaction and finish_interaction | Failed brush reset, retry, successful retirement and duplicate rejection |
| TimerRouter and Scheduler execute ordered commands | Services::manual_timer, evaluate_timers and Server::execute_timer | Timer properties, preset rejection and successful manual command |
| MqttController binds handlers to the selected model | Server::run_mqtt, Controller::sync and Topics::select | Local broker discovery, subscriptions, presets, consumables, command and disconnect |
| UpdaterRouter accepts actions, publishes progress and awaits confirmation | Server::run_updates, Services::queue_update, updater::Staged | Stable and nightly mirror tests, partial download cancellation, checksum, tampering and expiry |
| Phoenix restores maps and events after a restart | lifecycle::Sandbox, Server::checkpoint, MockValetudoRobot::restore_map | Corrupt recovery files, memory loop guard and updater_smoke.py |
| SystemRouter and ValetudoRouter report counters and logs | system::Diagnostics, Logger, Streams | Injected memory counters, multiline SSE, rotation and request limits |
| Shutdown releases streams, native sessions and listeners | Application::serve | Pending state request, port rebinding and process termination tests |

The simulator uses a local mutex. Vendor calls run on the driver's owner thread. No service lock is held while awaiting a command. Timer jobs stop on a failed preset and wait five seconds after successful presets. MQTT getters run off the async executor. Snapshot changes can coalesce, and broadcast lag can lose individual notifications. The app logs broadcast lag, republishes cached state and wakes MQTT. Driver event changes use a separate ordered observer that updates the service store before a capability returns. A slow store can delay command completion. The observer does not replay the same changes from the broadcast. A separate MiIO transport overflow reports lost events through `Event::Lagged`. See [driver queue limits](../drivers/PORTING.md#miio-sessions). Each SSE hub shares a single encoded event across subscribers. Full state events serialize the borrowed map and attributes in API field order. A terminated driver ends the application.

## Verification

Run from the repository root with the existing dependencies and browser build.

```sh
for crate in app drivers robot services mqtt protocols; do
    (cd "rust/$crate" && cargo fmt --check &&
        cargo test --locked --offline &&
        cargo clippy --locked --offline --all-targets --all-features -- -D warnings) || exit 1
done
cargo build --locked --offline --manifest-path rust/app/Cargo.toml
python3 -B rust/checks/http_diff.py
node rust/robot/tests/http_errors.cjs --check
python3 -B rust/checks/smoke.py
python3 -B rust/checks/live_smoke.py
python3 -B rust/checks/services_smoke.py
python3 -B rust/checks/updater_smoke.py
python3 -B rust/checks/mqtt_smoke.py
(cd rust/robot && node tools/profiles.cjs --check && node tests/dispatch.cjs --check && node tests/reference.cjs --check)
(cd rust/drivers && node --test tests/live.cjs)
(cd rust/mqtt && node tests/reference.cjs --check)
```

To replay the 86 original HTTP cases without updating the repository report, run the following from the same directory. The temporary copy contains the original expectations unchanged.

```sh
unset VALETUDO_SERVICE_FIXTURE VALETUDO_CONFIG_PATH VALETUDO_ASSETS PORT
export VALETUDO_HUMAN_READABLE_SYSTEM_ID=valetudo-mock
cargo build --locked --offline --manifest-path rust/app/Cargo.toml --features replay
python3 -B - <<'REPLAY'
from pathlib import Path
import shutil, subprocess, tempfile
with tempfile.TemporaryDirectory(dir="rust/app/target") as folder:
    shutil.copytree("rust/app-cases", Path(folder) / "rust/app-cases")
    binary = Path("rust/app/target/debug/valetudo").absolute()
    subprocess.run(["rust-anything", "app", "replay", folder, "--build", str(binary)], check=True)
REPLAY
cargo build --locked --offline --manifest-path rust/app/Cargo.toml
```

## HTTP integration

Keep the main listener on loopback. The HTTP/1 accept loop passes the socket peer through Axum's `ConnectInfo<SocketAddr>` extension to the external access middleware. The setting is captured at server startup. Basic auth settings are read for each request. Only a registered Duststreaming capability mounts the pre-authentication GET at `/_killswitch/camera`. Other model paths run after authentication.

The Basic Auth parser uses UTF-8 credentials, splits on the first colon and rejects line terminators in passwords. Both comparisons use input-sized buffers and check lengths separately. As in the original, changing the settings affects future requests. Existing streams stay open. Updating an already enabled account with an empty password sets an empty password. Supply the intended password on each update. Invalid UTF-8 and some noncanonical Base64 encodings are rejected more strictly than in Node.

The original checkout lacks `backend/lib/res/valetudo.openapi.schema.json`. HTTP writes use Express's fallback nonempty-body check and the individual router projections. The direct service API retains schema validation. MQTT reads redact all truthy private leaves, including malformed arrays and objects. Saving a redaction marker restores the prior value or omits the leaf if it was absent. The two contracts can differ. For example, the original NTP router accepts incomplete objects, while loading a standalone file on restart requires all NTP fields. Use full settings objects for persistent instances. A failed settings write on the HTTP path is logged, and the in-memory change remains visible as in Configuration.set.

### Camera supervision

The HTTP consent check precedes subscription. The default simulator has no
camera. On an embedded camera-capable model the supplied
`VALETUDO_SERVICE_FIXTURE.device.camera` object selects one of two sources.

| Input | Behavior |
|---|---|
| `{"port":12727,"peer":"127.0.0.1:13001"}` | The connected UDP receiver filters senders and treats the first packet as playback. |
| `{"port":12727,"supervise":true}` | On Unix the first subscriber starts the fixed executable named `duststreamer` beside the running binary. The file must be regular, executable and not a symlink. No command path is accepted from the fixture or API. |

Use only a disposable binary directory with a trusted synthetic helper.
The model supplies platform, device label, dimensions, frame rate and bit
rate. The device label is passed as an argument. The test producer never
opens it. The host and destination port are always 127.0.0.1 and the supplied
nonzero port. In supervised mode the UDP sender port is dynamic, so other
local senders could also feed the receiver. The child receives an empty
environment, closed input and discarded stderr. Control lines are limited
to 64 KiB. The app does not forward helper error text into the public log.

| Original | Rust | Verification |
|---|---|---|
| LinuxDuststreamingCapability and DuststreamerReceiver | [Device](src/device.rs) checks availability, binds UDP and tracks removal across Phoenix generations. | [HTTP tests](src/tests/audit.rs) and [helper scenarios](../checks/camera_diff.py) |
| DuststreamerProcess | [Supervisor](src/duststreamer.rs) handles fragmented PLAYING and ERROR lines, exit, SIGTERM, five-second escalation and reaping. | [Original process comparison](../checks/camera_reference.cjs) with the same [peer](../checks/camera_peer.py) |
| DuststreamerManager | [Camera](../drivers/src/roborock/camera.rs) and [session loop](../drivers/src/live/camera.rs) share lifecycle logic across three vendor families. | Driver clock tests, connection eviction, held firmware reply and Wasm decoding |

The first four subscribers share one process. A fifth replaces the oldest.
Before PLAYING, UDP data can reach a viewer but cannot cancel the 15-second
startup watchdog. After PLAYING, five seconds of silence ends the stream.
Failure closes viewers and prevents a retry for 60 seconds. Losing the last
viewer starts a three-minute idle grace period. Rust fires deadlines when
due. The upstream strict greater-than checks can miss an exact timer boundary.
A kill or disable stops delivery and marks the helper absent for the rest of
this run. It leaves the executable intact. Upstream attempts to unlink it.
Full process restart therefore restores availability if the file remains.

After building the UI and app, run `python3 -B rust/checks/camera_diff.py`
from the repository root. Add `--package` after packaging to check the
standalone binary. The harness copies the executable under `rust/app/target`,
creates disposable settings and a synthetic sibling, and cleans up both.
The normal build ships no helper. Run
`python3 -B rust/checks/camera_diff.py --package recover` separately to
exercise retry with two real cooldown intervals. Use
`python3 -B rust/checks/camera_diff.py --package startup` for a live helper
that closes stdout without reporting PLAYING. The startup watchdog should
terminate it after 15 seconds.

### Images and middleware

Image requests require an embedded live session, an enabled firmware setting and an obstacle ID in the current map. Only a driver-approved image key can select a temporary file decoded from `device.images`. Standalone requests return 404 and consume quota. The Dreame audit test verifies delivery through HTTP.

`http_diff.py` starts the original server and Rust executable with disposable settings. It compares route methods, headers, body parsing, errors, static ranges, timer changes, redaction, credential rotation, restart, compressed map events and media quotas. The media oracle adds camera and obstacle capabilities to the original mock with no installed streamer. `http_errors.cjs --check` verifies the negative capability vectors against the original Express handlers. Neither script is needed at runtime.

## Remaining boundaries

The executable does not load embedded device files, control host services, install updates or advertise outside loopback. Embedded auto-detection uses the supplied snapshot. The standalone harness requires explicit ports and stricter keys than the original JavaScript. Recovery is confined to the current process. Physical restart, Linux process tuning, real release downloads and executable replacement remain outside the fixture. Swagger UI and optional generated-schema validation are absent. The listener has no provider for globally routed IPv6 interface prefixes. Uncompressed SSE retains the bare event-stream media type required by the existing smoke test. Express includes a UTF-8 parameter. Rust emits simulator attribute updates immediately after commands, while the original mock does not consistently emit them. Socket backpressure uses bounded queues instead of the Node writableLength heuristic. MQTT discovery timing still needs separate verification. Slow firmware can delay subsequent commands and MQTT reads. Physical firmware and external brokers remain untested.
