# Port decisions

- Keep the original production entry points as the behavioral reference until the Rust port passes its compatibility checks.
- The ArchMe snapshot records the original architecture at commit 8f8ec1e. It stays fixed for comparison as the Rust port evolves.
- Compare the same simulator settings, port and input randomness on both implementations. Only the replay feature fixes the Rust Wi-Fi random source. HTTP recording normalizes timestamps, UUIDs and JSON key order. Exercise streaming and persistence separately over loopback.
- Keep Rust Anything's release gate closed until supported by evidence. Record unresolved behavior. Do not waive obligations, attest on behalf of the user, rewrite expected outputs to hide mismatches or switch production entry points.

## Delivery review on 2026-12-14

### Keep the host package local

The seven workspaces use their own Cargo.lock files. Keep the original npm
entry points and firmware builds in place. The host distribution embeds
the Rust browser and serves it with the API on one loopback origin. The
checkout supplies build-time resources. The native service can run with an
empty PATH. The browser still uses generated wasm-bindgen glue and requires
WebAssembly and ES modules. Use `VALETUDO_ASSETS` only for an explicit,
trusted public tree. It replaces the entire embedded tree. Keep settings
and logs separate. The [handoff](HANDOFF.md) gives the build and run commands.

[Valetudo.js](../backend/lib/Valetudo.js) starts services around a selected
robot. [The Rust host](app/src/main.rs) defaults to a disposable mock with
MQTT, NTP, advertisement and updates disabled. Exercise external boundaries
with supplied snapshots, loopback peers and inert update targets. A Phoenix
cycle recovers in process. Camera supervision is opt-in and needs a trusted
sibling executable. Disabling it preserves the executable, whereas upstream
attempts to remove it. These differences preclude physical deployment.

### Match conditional downloads at the HTTP boundary

[WebServer.js](../backend/lib/webserver/WebServer.js) mounts Express static
files and [ValetudoRouter.js](../backend/lib/webserver/ValetudoRouter.js)
sends the log file. Both rely on the checkout's `send` and `fresh` behavior.
The original returned a complete file for a stale `If-Range` where Rust
returned 206 or 500. Range processing also ran ahead of matching cache
validators. [The shared file handler](app/src/http/files.rs) now evaluates
preconditions and cache freshness before byte offsets. A tag condition
takes precedence over its date counterpart. Dates compare at whole-second
precision. A reload with `no-cache` bypasses freshness. Preserve the
original generic 500 for failed preconditions and unsatisfiable ranges.

[Direct comparisons](checks/http_diff.py) use the original file's validators
against both servers. [Package checks](checks/package.py) use the running
copy's own validators because extraction changes modification times. The
tests cover HTTP dates, invalid input and weak tags. JavaScript Date.parse
can accept additional nonstandard strings. Arbitrary date spellings and
multi-range combinations remain unproven.

### Separate integration results from the migration decision

Run [verify.sh](checks/verify.sh) and then [wasm.sh](checks/wasm.sh) with
the same package. The second script compares the two frontends sequentially
to avoid contention during real simulator ticks. The Rust browser runs
under Node with Happy DOM and Skia in these checks. The shared backend
isolates frontend differences. Separate HTTP comparisons use the actual
Node backend. Replays do not report a fallback rate.

`rust-anything obligations . --check` exited 1 with 2,478 missing case
records and six incompletely enumerated families. Standalone integration
tests do not establish unit gates. No bindings, waivers, attestations,
app lift or production cutover were made. Keep the release decision open.
