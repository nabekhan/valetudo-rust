# Comparing the Rust backend with the original

Run from the repository root with the original Node dependencies, generated
Midea protobufs, reference frontend build, Python 3, Rust Anything and cached
Cargo dependencies available. The tests use loopback peers and synthetic data.
Use a writable Cargo cache and scratch directory. This checkout has a local
copy of the cache under the app build directory. If that directory is
cleaned, set `CARGO_HOME` to a populated offline cache and recreate
`rust/app/target` before setting `TMPDIR`.

```sh
export CARGO_HOME="$PWD/rust/app/target/parity-cargo"
export TMPDIR="$PWD/rust/app/target"
sh rust/checks/backend.sh
rust-anything obligations . --check
```

The first command after the exports runs formatting, locked offline tests,
strict Clippy and local comparison checks. It builds with the replay feature
for the saved HTTP suite and restores the normal debug executable. The second
command reports the repository's independent migration gate. As of this
comparison it exits 1 with 2,484 blockers, comprising 2,478 obligations
without recorded cases and six families whose enumeration is incomplete.
The local checks do not bind or attest obligations.

## Focused checks

```sh
cargo test --offline --locked --manifest-path rust/drivers/Cargo.toml original_telemetry
cargo test --offline --locked --manifest-path rust/protocols/Cargo.toml --test maps
cargo test --offline --locked --manifest-path rust/services/Cargo.toml original_scheduler
cargo build --offline --locked --manifest-path rust/app/Cargo.toml
python3 -B rust/checks/http_diff.py
python3 -B rust/checks/map_diff.py
python3 -B rust/checks/timer_diff.py
# Camera scenarios also need sh rust/browser/build.sh
python3 -B rust/checks/camera_diff.py
python3 -B rust/checks/camera_diff.py recover
cargo test --offline --locked --manifest-path rust/drivers/Cargo.toml original_multi_property
python3 -B rust/checks/rejection_diff.py
```

| Boundary | What is compared |
| --- | --- |
| HTTP settings and access | `http_diff.py` compares the original routers with Rust, including malformed private MQTT fields, missing credentials, redaction round trips, Basic Auth parsing, password rotation and authenticated restart. `smoke.py` separately checks the Rust public asset boundary. |
| [Camera](checks/camera_diff.py) | Run the original Duststreamer manager and Rust supervisor with the same executable and UDP destination. Compare S8 arguments, packet data, refusal on failure and process termination. The optional recover case waits 61 seconds on each runtime and checks a fresh Rust stream after cooldown. The regular suite also exercises the release Wasm viewer. |
| [MiIO bursts](drivers/tests/session.rs) | The original Roborock and Dreame cloud handlers supply 150 callbacks apiece. Rust receives the same encrypted requests and completes a command before draining the callbacks. The checks preserve a map frame within the Dreame burst and the subsequent connection notification. |
| [Vendor state](drivers/PORTING.md) | 1,192 successive updates across 12 models. The original JS and Rust each reduce their own state and report events and poll requests. |
| [Map parsers](protocols/README.md) | 34 original binary samples, 39 damaged variants and 31 incremental Midea updates. Cases distinguish a rejected frame from an ignored one. |
| [Map uploads](checks/map_diff.py) | Roborock, Dreame and Viomi decode identical uploads on both sides. Each sequence checks the full map, preservation after a bad upload, new nonces, room lists and restrictions. |
| [Scheduling](services/PORTING.md) | 14 synthetic clock samples plus 46 HTTP and state observations and eight imported timer cases. Seven warnings and errors are compared by level, timer ID and diagnostic prefix. Runtime exception details are excluded. The process check includes the real five-second firmware wait. |
| [Capability routing](robot/PORTING.md) | 251 captured Express calls and responses, including singleton arrays accepted by the original method lookup tables. |
| [HTTP failures](checks/rejection_diff.py) | Rust Anything records a fresh 46-request flow twice on JS and replays it on Rust. It includes 43 error responses plus three successful controls. The disposable recording leaves the original 86 saved cases intact. |

## Integration limits

The runtime is native Rust. Node is required for the direct JS comparisons
in the test suites. A successful comparison establishes the particular
inputs exercised. It does not establish coverage of every vendor model,
malformed wire format, firmware version or schedule. The map decoder retains
a 16 MiB inflation limit. The 3irobotix raw diagnostic API reports a missing
advertised image while the compressed upload path ignores that frame. The
scheduler compares job order at dispatch, without assuming completion order
for concurrent firmware operations. The tests do not contact physical
robots, change the host clock or exercise real network provisioning.

The debug build includes the fixes. To refresh the independent executable
with the embedded Rust browser, follow [PACKAGING.md](PACKAGING.md).
The native package and original npm entry points are unchanged by these
checks.

## Source inventory and audit

Use Python 3.9+ on a Unix host, Node with the original checkout's installed
dependencies (including TypeScript), and generated Midea protobufs. Run from
the Rust repository root. The tracker checks for a clean original at
`8d38e5f5e57a5fc9c526d1a19d15505f4ab8c65b`. Keep the reference read-only.
The checks never launch a device or bind a service.

```sh
export VALETUDO_ORIGINAL="$HOME/Valetudo"
python3 -B rust/checks/parity.py init
python3 -B rust/checks/parity.py matrix
python3 -B rust/checks/parity.py inspect --case 'export/BasicControlCapability'
python3 -B rust/checks/parity.py audit
python3 -B rust/checks/parity_test.py --coverage rust/app/target/coverage.json
```

The default journal is `rust/app/target/parity.json`. Use the same
`--state PATH` on each command to select another journal under that directory
or in external scratch space. Keep previous journals when switching revisions.
Each invocation rebuilds the reference inventory and checks both Git revisions
and a digest of candidate files, including untracked, nonignored files.
A changed candidate needs a fresh journal. The original's ignored build
artifacts and installed dependencies are local prerequisites. Rebuild them
from the pin before making release claims.

The matrix constructs each exported robot offline in both modes, using the
transport doubles from `robot/tools/profiles.cjs` in a temporary directory.
It compares identity, ordered capability lists and individual declarations
with the Rust profiles. The separate behavior IDs remain unknown. The export
list includes base classes. The endpoint list expands the Express mounts,
shared and inherited handlers, model routes and private cloud listeners.
Config IDs are JSON pointers into the shared fresh-install defaults for each
build. Environment overrides and migration require separate observations.
The TypeScript parser indexes JSX callbacks and navigation, mutation and event
calls, lifecycle methods, event edges, timers and state assignments. Stable
site IDs use path, expression digest and occurrence among identical expressions.
These are source sites. Branch combinations and dynamic actions require
additional discovery. A successful inspect checks the source fixture and
shows the last observation or unknown.

Use `python3 -B rust/checks/parity.py observe --observations FILE` to import
a completed comparison from a trusted local runner. Copy the exact
`candidate` object from init into FILE. The other field, `results`, maps
case IDs to records with `status` equal to `completed`, a reproducible
`command`, a redacted `fixture` identifier and the two non-null JSON
observations `original` and `rust`. Use the matrix for declarations.
Keep raw evidence separately. The importer hashes both values, records
differences and trusts the runner's provenance. Never submit placeholders,
skips or registration results for behavior. Commands are metadata only.
Each batch commits atomically under a lock. Retry identical batches after
an interruption. Conflicting results require investigation and a new journal.

Audit emits per-domain counts and outstanding IDs. It fails on missing,
altered, duplicate, stale, unequal or unknown cases. The integration test
expects a failing final audit while behavior is unknown. The omission and
interruption demonstrations use disposable journals.

## Model behavior replay

Build the five local packages from the same checkout before comparing vendor
selection. Run the matrix and import the behavior observations into one fresh
journal. The command exits nonzero on a missing reference, an unmatched
request, an unexpected dispatch or an unintended write.

```sh
export VALETUDO_ORIGINAL="$HOME/Valetudo"
sh rust/app/package.sh all
state=$(mktemp -d)
python3 -B rust/checks/parity.py matrix --state "$state/state.json"
python3 -B rust/checks/models.py --output "$state/models.json"
python3 -B rust/checks/parity.py observe --state "$state/state.json" --observations "$state/models.json"
```

The runner builds the cross product of original models, modes and registered
capability names. Representative requests use the Express route vectors
and model-specific presets. Each starts with a fresh robot. The original
router and Rust driver dispatch use in-memory command peers. Rust receives
the recorded synthetic replies in order. The comparison includes operations,
command payloads, replies, host calls, HTTP results, ordered attributes and
map update counts. Statistics timestamps must fall within the run and Dreame
manual control nonces must be integers from 0 through 999. Only these
generated values are replaced with stable tokens. The Viomi HTTP adapter
reads language fields to preserve missing properties. Its operation maps to
the original language getter. Simulator requests use the direct Rust router
and a fixed random source. Camera cases check the installation probe.
Streaming and wire transport tests run separately. Extra reads exercise
properties, presets, and status. Do Not Disturb and map snapshot reads
include malformed replies and normal controls. The original runtime
checks prototype membership before crediting an inherited export. Viomi
water selection overrides getPresets and supplies no base-method evidence.

The upstream release bundles all vendors. To compare a single-vendor
package, the harness gives the upstream factory only that vendor's exports
in a disposable process. It checks every excluded implementation against the
native package and verifies the configuration and directory after rejection.
The replay covers representative behavior per capability, including cold
map failures and successful edits after map loading. It does not exhaust
all settings, sequences, transport faults or hardware combinations.

## Protocol and recovery traces

With the original checkout and local build tools configured as above, run

```sh
python3 -B rust/checks/traces.py --output rust/app/target/traces.json
python3 -B rust/checks/parity.py observe --state rust/app/target/state.json --observations rust/app/target/traces.json
```

Use a fresh journal for each revision. Eight lifecycle/replay cases cover
loopback MiIO retries, MQTT grants, disconnects and queue pressure, interrupted startup,
clock changes and damaged maps from three vendors. The replay compares
decoded maps and subsequent reads. The upstream parser rejects damaged
input internally while the native upload handler acknowledges receipt.
Both preserve the last valid map. The MQTT comparison checks command
effects, actual simulator dispatch order through reconnect, counters,
subscriptions and saved settings. Only the replay build emits fixed action
labels when VALETUDO_TRACE_OUTPUT is set. Scheduler shutdown is unverified. Differences in
simulator status publications remain open as described in mqtt/PORTING.md.

## Seeded failure replays

The simulator harness shuffles malformed and valid requests, reads back
the result of each write, and follows timer creation through deletion.
Seed 40217 replays the first failures. Other seeds add mixed weekday
fixtures. The voice-pack case waits for the simulated install to finish.
All values are synthetic. No voice URL is fetched.

```sh
python3 -B rust/checks/hunt.py --seed 40217
python3 -B rust/checks/hunt.py --seed 40218
```

For a regression comparison, build the previous revision in an isolated
directory and repeat each command with `--baseline-binary /absolute/path/to/valetudo`.
A mismatch exits nonzero. The baseline files under rust/app/target contain
the ordered inputs and results and have no candidate identity, so the
tracker cannot accept them as current results.

Run the documented model, protocol and serial browser comparisons on the
same files first. Then collect all observations into a fresh journal.

```sh
target=rust/app/target
python3 -B rust/checks/cloud_routes.py
python3 -B rust/checks/web_routes.py
python3 -B rust/checks/service_routes.py
python3 -B rust/checks/sweep.py "$target/cloud.json" "$target/web.json" "$target/services.json" "$target/models.json" "$target/traces.json" \
  "$target/hunt-40217.json" "$target/hunt-40218.json" rust/browser/target/browser.json
python3 -B rust/checks/parity.py matrix --state "$target/combined.json"
python3 -B rust/checks/parity.py observe --state "$target/combined.json" --observations "$target/sweep.json"
python3 -B rust/checks/parity.py audit --state "$target/combined.json"
```

The collector starts debug and release builds with disposable device
fixtures. It checks first-boot files against the original Configuration
class and records only digests of individual defaults. A concrete model
dispatch also supplies evidence for its named export and the routed
endpoint. Those witnesses cover specific requests. Unobserved handlers and other branches remain unverified. Audit exits
nonzero while outstanding IDs remain.

The unvalidated timer router preserves submitted day values and sorts
numeric values as JavaScript does. For mixed nonnumeric lists shorter than
64 entries, the comparison uses the pinned engine's short-list order.
Longer malformed lists use bounded stable sorting within numeric runs.
Their exact ordering across nonnumeric values is unverified. The strict
schema validator still rejects invalid day values.


The service replay compares ordered state reads, unknown event IDs,
already processed events, invalid updater transitions and timer execution
including delayed presets and failures. It checks generated IDs and dates
before normalization and retains per-response digests. The MQTT window
trace supplies the original publisher with a controlled writable length.
A loopback broker withholds a QoS 1 acknowledgement to reach the same
native byte budget. Both accept a new value at 1 MiB and reject it one
byte above. Queue accounting differs across transports. The native
8 MiB packet ceiling remains in force. The replay does not establish
identical buffering under arbitrary load.

The cloud replay drives real Express handlers and native routers with
synthetic registration, map, voice and upload requests. HTTPS, firmware
and MQTT transports are local test doubles in that replay. Web checks
use disposable loopback servers. The SSDP comparison uses one synthetic
identity. Runtime info checks validate types, common fields and native
environment redaction. CPU counters differ across operating systems.

The stream replay compares first predictions, subsequent map reads,
updater warnings for known actions, explicit attribute notifications,
oldest-client eviction, heartbeats and shutdown. An injected notification
exercises the original attribute listener because its mock fan setter
changes an object in place. The native simulator sends an extra event
without that injection. Unknown updater action values stay out of native logs.

The updater replay controls asynchronous job completion and the expiry
callback. It checks rejected transitions, errors, progress, staged-file
cleanup and provider changes without installation. The MQTT error replay
uses two refused connections and two protocol errors. Compare counters
and state after peer closure and resumption. The report retains the earlier
state difference in `transportDifferences`. Rust closes the transport when
its client library rejects the input. The JavaScript client may remain
disconnected, ready or alert until the peer closes. The replay checks both resumed and reset sessions.
The original resubscribes twice to the same eleven topics after session
loss. Native subscriptions cover those topics once. If disabled during
an outage, the reference tries to reconnect while Rust stays disconnected.
The report keeps this observation in `disableDuringOutage`.

The configuration collision test runs entirely in a temporary directory.
The reference replaces the first backup on a second invalid input. The
native service preserves that backup and rejects the second recovery.
The standalone and device executables refuse malformed settings without
resetting authentication or overwriting the backup.

### Startup bursts and navigation boundaries

The loopback MQTT test withholds the first metadata acknowledgement and
sends 65 nonretained commands. It checks every acknowledgement and the
final STOP after discovery completes. Rust limits pending messages to
1,024 and combined topic and payload bytes to 16 MiB. Additional messages
increment the error count. The test covers the native controller. It does
not establish equivalence with the original broker client under overload.

The desktop and mobile fixtures intercept Wi-Fi changes, check cancellation
and confirmation, and return an inert document for the final reload.
They also verify that the read-only page omits the form. A drawer panel
click, an ordinary letter and Escape dismiss the drawer. Tab keeps the
Rust drawer open for keyboard navigation. The reference closes it.

Chrome and WebKit record history separately from the destination check.
From Connectivity, an invalid route adds two entries in the reference
and one in Rust. Back redirects home again in the reference. Rust replaces
the invalid entry so Back returns to Connectivity.
