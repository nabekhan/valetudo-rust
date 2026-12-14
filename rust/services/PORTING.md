# Valetudo local services

> This review describes the initial loopback port. See [device integration and software parity](../DEVICE.md) for the current runtime options and remaining gaps.

This crate handles local service requests for the simulator, standalone vendor sessions and embedded vendor fixtures. It compiles the repository's default configuration and OpenAPI configuration schemas into the library. Build metadata is optional. A clean source checkout uses the package version and an unknown commit.

| JavaScript component | Rust module or method |
| --- | --- |
| Configuration, ValetudoRouter | config, Services::request |
| TimerRouter, Scheduler, actions, pre_actions | scheduler, Services::evaluate_timers and manual_timer |
| ValetudoEventStore, event handlers, ConsumableMonitoringCapability | events, Services::observe_consumables and consumable_reset |
| NetworkAdvertisementManager, SSDPServer, SSDPRouter | discovery |
| NTPClient | ntp, Services::ntp_query and complete_ntp |
| Updater, UpdaterUtils, GitHub and nightly providers | updater::Check, updater::Provider, updater::storage and updater::catalog |
| Download and apply steps | updater::Staged, Services::download_progress and Services::staged_download |
| PhoenixManager and PhoenixCycleData | phoenix::Cycle, Services::restore_cycle |
| Logger and embedded resource controls | logging::Logger, system::Diagnostics, system::configure and system::memory_excess |
| MQTTRouter, SystemRouter | Services::get, system |

## Behaviour and boundaries

* Timers use UTC Sunday zero and a one-minute initial delay. `TimerJob.id` carries the stored definition ID into the scheduler log. Callers constructing jobs directly must supply this field. Presets precede cleaning by five seconds. The host dispatches returned PUT requests. The legacy tick interface acknowledges queued actions. The app calls `timer_runs` once per minute with robot wall time in milliseconds. It gates scheduled actions on the build time and synchronization state. The seconds-based `tick` and `due_timers` helpers assume the caller already trusts its clock. The app uses `manual_timer_run` for immediate runs. Both return `TimerRun` outcomes so the host can warn on unsupported types, report malformed definitions and run valid jobs. The job-only interfaces `evaluate_timers` and `manual_timer` preserve the original library API. An imported, unsupported action or preset returns `Ok(None)` without any robot commands. A missing action or missing preset parameters returns a failure. A missing preset value fails when its turn arrives. Empty segment selections produce `TimerJob.cleanup = None`, which fails after any successful presets and the five-second wait. Never send that failure as a full cleanup. Both paths use ordered jobs to wait for each preset and cancel cleanup on failure. It uses prepare_interaction and finish_interaction to acknowledge successful event commands.
* Events retain insertion order for replacements and expose the newest 50 first. Rehydration accepts the known classes. Configuration writes use atomic replacement. Direct `Services::request` calls report persistence errors and keep the previous state. The HTTP fallback path logs an I/O failure and still publishes the new state in memory, matching the original router. A successful HTTP response alone does not prove the new credentials will survive restart. `Services::new` can normalize the supplied file and preserves an existing recovery backup. The executable uses `Services::open_standalone`, `Services::open_embedded_mock` or `Services::open_vendor_fixture` for strict startup validation. They migrate obsolete MQTT keys in memory and defer file changes until a successful write. `on_change` delivers synchronous notifications after commits, event raises and processing. `event_snapshot` supplies MQTT and can be passed to `rehydrate_events` by a recovery host. Ordinary shutdown does not persist events.
* The mock identity defaults to valetudo-mock. Discovery uses that identity for a stable UUID without reading MAC addresses. Use `set_discovery_macs` for original UUID generation from an injected ordered address list and `set_bound_port` for a dynamic HTTP port. The [application fixture](../app/PORTING.md#embedded-service-fixture) owns listener binding, reannouncement and interface checks.
* NTP uses a caller-provided transport and clock. The decoder retains the upstream dependency's unusual receive and transmit offsets. A host can use synchronous `poll_ntp` or obtain a query under lock, exchange the packet outside the lock, then call `complete_ntp`. Stale generations cannot write the clock. The simulator never changes system time.
* The HTTP updater queues one operation at a time. A host drains `take_update` after `Change::Updater`, performs I/O outside the service lock and returns the result with the job ID. Reconfiguration and reset drop staged descriptors and invalidate stale completions. `Check::fetch` uses a supplied metadata transport. Stable releases select the next chronological version when possible. Nightly builds compare commits, tolerate a missing optional manifest and require a fresh one before download. The [application worker](../app/src/update.rs) owns the transport, download lifetime, confirmation deadline and publication.
* The separate synchronous `check_update`, `begin_download`, `download_chunk` and `finish_download` calls remain available for offline checksum tests. They retain no file. Applying from that interface alone returns 501. The HTTP worker retains a verified open file through confirmation and rechecks the digest during copying.
* Logging uses a process-local threshold, millisecond UTC prefixes, an optional append descriptor and a 4 MiB rotation check every 100 accepted messages. The app provides the file and emits individual log lines over SSE. The public diagnostics omit environment and command-line arguments. Linux CPU deltas cover user, nice, system, idle and IRQ time. Other hosts use aggregate busy and idle values. Peak memory uses the larger of sampled RSS and the Linux high-water mark when available.
* Phoenix history is newest first, capped at ten entries. The fourth restart within sixty seconds fails. Restored events precede the new update or memory warning in insertion order. The host owns recovery files. A `ProcessControls` adapter must explicitly supply OOM and priority operations. The executable supplies only temporary fixture files. Rust has no V8 heap or forced garbage collection.
* This service subset does not establish an independent rust-anything bridge gate or whole-app lift. The parent app owns replay checks and transport wiring.

## Verification

The two ValetudoEventStore_test.js rehydration cases map to rehydrate_standard_events_and_ignore_unknown_classes. The four UpdaterUtils_test.js cases map to selection_uses_next_release_latest_unknown_and_force. Both GithubValetudoUpdateProvider_test.js fixtures run in parse_ordered_and_unordered_original_overviews. These eight original Node tests passed.

The scheduler test invokes [the original JS classes](tests/scheduler.cjs) with a synthetic wall clock and capability recorder. It checks 14 time samples, including UTC week rollover, embedded clock gating, the exact one-hour catch-up boundary, numeric property ordering and integral JSON decimals. [The loopback comparison](../checks/timer_diff.py) exercises both servers with real delays, imported definitions, rejected edits and preset side effects.

The Rust tests also exercise rotation, crash-loop timing, CPU deltas, strict storage thresholds and stale updater jobs. [App tests](../app/src/tests/updater.rs) exercise both release channels, error handling and lifecycle integration. Other Rust tests cover settings recovery, secret handling, event interactions, timers, diagnostics, discovery, NTP retries, nightly metadata, checksums and expiry. Run the checks from this directory.

```sh
cargo fmt --check
cargo build --locked
cargo test --locked
cargo clippy --all-targets --all-features -- -D warnings
cargo clippy --lib -- -D clippy::pedantic
cargo doc --no-deps
```
