# Rust browser audit · 29-ui-audit

This audit covers the original checkout identified in [MAP.md](../MAP.md).
I compared the [ArchMe snapshot](../research/archme.json), the eight router
files under `frontend/src`, the app bar, the API client and the page components
with the Rust browser. The source contains 29 distinct pages. All 29 have
Rust render paths. Provisioning and the welcome dialog sit outside the route
tree. No browser workflow in the 27 ArchMe sequences involving `root.ui`
is known to lack an implementation. The evidence below has limits, especially
for physical input, GPU rendering and real devices.

## Route inventory

Paths follow the hash. The implementation column is relative to `src/web`.
The last column names tests in `tests/dom` or `tests`. Some exercise multiple pages
in one scenario. Source comparisons run only in tests.

| Path | Original page and behavior | Rust implementation | Evidence |
|---|---|---|---|
| `/` | HomePage, live map, responsive controls, presets, dock, current statistics | dashboard, canvas, live.rs | controls, map, edit, compare |
| `/robot/consumables` | Consumables, lifetime and reset | device/care.rs | device, device-simulator |
| `/robot/manual_control` | ManualControl, joystick, keyboard, directional pad, camera | manual.rs, video.rs | controls standard, high, video |
| `/robot/total_statistics` | TotalStatistics, totals and achievements | device/stats.rs | device full, polling |
| `/robot/camera` | Duststream, availability, video and fullscreen | video.rs, ../video | device directVideo, video, unavailable, invalidVideo |
| `/options/map_management` | MapManagement, persistence, mapping pass, reset, export | pages.rs, setup.rs, maps.rs, device/care.rs | edit, device snapshot |
| `/options/map_management/segments` | EditMapPage, rename, split, join, material | canvas/actions.rs, ../editor | edit, map limited, statusFailure |
| `/options/map_management/virtual_restrictions` | EditMapPage, walls and no-go or no-mop areas | canvas/actions.rs, ../editor | edit, map limited |
| `/options/map_management/annotations` | EditMapPage, curtains, thresholds and ramps | canvas/actions.rs, ../editor | edit, map limited |
| `/options/map_management/robot_coverage` | RobotCoverageMapPage, thick path and help | canvas, live.rs | map, map statusFailure |
| `/options/map_management/spectator` | SpectatorMapPage, map and resizable video | pages.rs, video.rs, canvas | map, device video |
| `/options/connectivity` | ConnectivityOptions, capability-dependent links | pages.rs | compare, shell |
| `/options/connectivity/auth` | AuthSettingsPage, visibility, redaction and save | settings.rs | shell, setup, simulator |
| `/options/connectivity/mqtt` | MQTTConnectivityPage, broker, TLS, identity, credentials, topics and status | settings/mqtt.rs, settings/status.rs | setup, setup-simulator |
| `/options/connectivity/networkadvertisement` | NetworkAdvertisementSettingsPage, hostname and discovery toggle | settings.rs | shell, setup-simulator |
| `/options/connectivity/ntp` | NTPConnectivityPage, validation, save and robot time | settings.rs, settings/status.rs | setup polling, setup-simulator |
| `/options/connectivity/wifi` | WifiConnectivityPage, status and reconfiguration | setup.rs, settings.rs | shell fallback, setup |
| `/options/robot` | RobotOptions, model-dependent switches and choices | device/options.rs | device full, limited, errors |
| `/options/robot/system` | SystemRobotOptions, sound, voice packs and quiet hours | device/system.rs | device, device-simulator |
| `/options/robot/quirks` | Quirks, vendor-specific values | device/options.rs | device full, errors |
| `/options/valetudo` | ValetudoOptions, friendly name, provider, restore defaults, camera consent, seasonal activation | settings.rs, activation.rs | setup, admin settings, device consent |
| `/options/valetudo/analytics` | Analytics content and illustrations | pages.rs, copy/analytics.html | setup settings |
| `/valetudo/timers` | Timers, create, edit, delete, local time, presets, rooms and immediate execution | timers.rs, timers/editor.rs, ../schedule.rs | schedule, schedule-simulator |
| `/valetudo/log` | Log, history, stream, filtering and level | live.rs, api.rs | admin logs, race, shell log-window, admin-simulator |
| `/valetudo/updater` | Updater, check, release notes, download and apply | admin.rs, ../admin/updater.rs | admin updater, admin-simulator |
| `/valetudo/system_information` | SystemInformation, robot, service, runtime and host details | admin.rs, ../admin/diagnostics.rs | admin diagnostics, admin-simulator |
| `/valetudo/ai` | ValetudoAI, local dialogue, reset, MovieNight, Woodcock and AprilFools | chat.rs, chat, ../eliza.rs | shell assistant, setup activation, eliza-reference |
| `/valetudo/help` | Help, formatted guidance and links | pages.rs, copy/help.html | setup-copy, setup, shell assistant |
| `/valetudo/about` | About, project information and credits | pages.rs, copy/about.html | setup-copy, admin |

`tests/routes.rs` compares the route leaves in both directions with
AppRouter, RobotRouter, ValetudoRouter, OptionsRouter and its four subrouters.
It also compares drawer order, labels, parents and titles with ValetudoAppBar.
The camera and spectator guards accept an unknown configuration while loading,
then redirect when disabled. Their links require explicit enablement. The
Wi-Fi and three editing routes require matching capabilities. Manual driving,
statistics and consumables have separate drawer and direct-link rules.
Unknown Valetudo settings children return to their settings index. Other
unknown paths go home. Rust canonicalizes relative, escaped and mixed-case
hash paths, so their final URL and title can differ from React Router.

## ArchMe flows at the HTTP boundary

The snapshot contains 43 sequences and seven grouping stories. These are
all sequences with a browser participant, grouped by the interaction tested.
Endpoints are relative to the document's `./api/v2`. For capability names
the client uses `/robot/capabilities/<name>Capability`.

| Story IDs | Browser responsibility | Exercise |
|---|---|---|
| `open` | Load the bundle, read capabilities and service information, select provisioning or dashboard, fetch robot details and show welcome | shell, simulator, compare |
| `provision` | Scan Wi-Fi, select SSID, submit credentials and observe connection state | shell wifi, setup provision |
| `advertise` | Read properties and write network advertisement configuration | shell, setup-simulator |
| `access` | Save HTTP Basic settings and handle subsequent authentication challenges | simulator, setup transactions |
| `mqtt_setup` | Write MQTT settings and poll connection state | setup settings, polling, setup-simulator |
| `map_live`, `watch` | Read map and attributes, subscribe to MapUpdated and StateAttributesUpdated, handle reconnect and stale GETs | shell reconnect, map, controls concurrent, compare |
| `rooms`, `zones`, `goto` | Submit ordered segment IDs, repeated zones or target coordinates | edit, simulator |
| `rename`, `restrict`, `reset_map` | Change segment names, replace restrictions and confirm reset | edit, map limited |
| `basic`, `preferences`, `docking` | Issue cleaning, return, preset and supported dock commands | controls dashboard, errors, feedback |
| `drive` | Enable manual mode, sample movement and disable | controls standard, high |
| `stats`, `replace` | Read totals and reset the selected consumable type and subtype | device full, resets, device-simulator |
| `camera_view` | Check configuration and streamer, open MPEG transport stream, render and disconnect | device video, unavailable, directVideo, video-reference |
| `save_timer`, `now` | Create or update weekly UTC schedules and send execute_now | schedule interactive, schedule-simulator |
| `sync` | Save NTP configuration and refresh synchronization status | setup polling, setup-simulator |
| `event_response` | Show outstanding events, send interaction and refresh badge | schedule notifications, schedule-simulator |
| `logs` | Read host and runtime information, fetch log history and merge live lines | admin diagnostics, logs, race |
| `check_version`, `install` | Check provider, observe state, download, confirm apply and detect version changes | admin updater, admin-simulator, shell |

The other 16 sequences cover eight vendor exchanges, boot, simulation,
recovery, scheduled execution and four broker or automation exchanges.
They have no browser participant. The browser tests exercise the client
boundary. They cannot establish firmware behavior, broker delivery, LAN
advertisement, scheduled execution or installation on hardware.

## Changes in this audit

* `src/shell.rs` accepts relative hashes, decodes percent escapes per segment
  and applies guards after normalization. An encoded slash stays inside its
  segment. The new source comparison and direct-link tests cover every page
  with full and empty capability lists and all three camera states.
* Editor and coverage routes defer canvas setup until robot status arrives.
  A failed initial attributes request displays “No robot status”. A later SSE
  event mounts the editor against the cached map without another map GET.
  The new statusFailure scenario reproduced premature rendering before the fix.
* `src/web/api.rs` starts a five-minute expiration timer when a route releases
  its queries. A query mounted again cancels expiration, including fresh
  cache hits. Returning while a refresh is pending joins that request.
  The log keeps a 256 KiB rolling window and renders its latest cached
  lines during the refresh. Global observers remain active. This approximates the original
  QueryClient at route granularity. Closing an individual widget on a page
  does not start its own expiry timer.
* `src/eliza.rs` compiles the bundled rules with Rust regex-lite, applies
  word substitutions and cleanup rules, tracks the last answer per rule
  and recalls saved replies. A native test compares 516 turns with the
  installed eliza-as-promised library across three fixed random draws.
  `src/web/chat.rs` restores multiline composing, Shift+Enter, focus, pending
  indicators, filtering, quit and reset. The two special interactions in
  `src/web/chat/` implement MovieNight with animation frames and Woodcock
  with SVG and Web Audio. They release resources on navigation.
* `tests/bundle.sh` checks generated files byte for byte, inspects module
  imports and rejects extra scripts, Wasm modules and executable markup in
  the served HTML and SVG files. The bundle contains 83 files. The only
  script is the wasm-bindgen web module with one initialization call.
  It fetches `./valetudo_bg.wasm`. All 334 Wasm imports are functions supplied by the
  generated module's internal `./valetudo_bg.js` namespace. There is no
  separate runtime dependency on that filename. The map worker runs the
  same generated module. Original application code runs only as a test
  oracle. The build reads checkout artwork, public files, music and fonts.

## Reproduction

The comparison fixtures need a separate original checkout with its npm
dependencies and frontend build, Node 24, the Rust Wasm target and
wasm-bindgen 0.2.130. Set `VALETUDO_ORIGINAL` to that checkout's absolute
path. The release application has no dependency on it.

```sh
sh rust/app/package.sh
python3 -B rust/checks/browser_vendor.py --package
python3 -B rust/checks/browser_report.py --begin
cd rust/browser
export VALETUDO_TEST_APP="$PWD/../app/target/dist/valetudo"
npm ci --prefix tests/dom
cargo fmt --all -- --check
cargo test --locked
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo clippy --locked --target wasm32-unknown-unknown --all-targets --all-features -- -D warnings
RUSTDOCFLAGS="-D warnings -D missing-docs" cargo doc --locked --no-deps
./build.sh
tests/bundle.sh
node tests/reference.mjs --check
node tests/video-reference.mjs --check
for profile in desktop mobile; do
  node --disallow-code-generation-from-strings --frozen-intrinsics tests/dom/compare.mjs "$profile"
  node --disallow-code-generation-from-strings --frozen-intrinsics tests/dom/compare.mjs "$profile" navigation
  node --disallow-code-generation-from-strings --frozen-intrinsics tests/dom/compare.mjs "$profile" provision
  node --disallow-code-generation-from-strings --frozen-intrinsics tests/dom/compare.mjs "$profile" controls
  node --disallow-code-generation-from-strings --frozen-intrinsics tests/dom/compare.mjs "$profile" readonlyWifi
done
node tests/simulator.mjs
# Both engines are required for the combined report
npm install --prefix target/playwright --no-save playwright-core@1.65.2
node target/playwright/node_modules/playwright-core/cli.js install webkit
node tests/simulator.mjs --webkit
for engine in chrome webkit; do
  node tests/embedded-wifi.mjs "$engine"
  for view in desktop mobile; do
    for model in DreameD9ValetudoRobot ViomiV8ValetudoRobot; do
      node tests/profiles.mjs "$engine" "$view" "$model"
    done
  done
done
sh tests/dom/run.sh
node tests/dom/shell.mjs cache
for scenario in directVideo consent polling; do
  node tests/dom/device.mjs "$scenario"
done
python3 -B ../checks/browser_report.py
```

The report under `target/browser.json` can be imported into a fresh parity
journal with `observe`. Run these commands serially and stop on any failure.
The collector rejects observations older than the start marker and changes
to the source tree. Its tested revision and content digest identify the run.
A subsequent commit of the identical files can reuse those observations.

The profile tests replay standalone D9 and V8 capability lists over a
loopback simulator with synthetic status, presets and timers. They end the
first attributes stream after START and send the cleaning state on the
second stream. The report compares controls, menu entries, selected read
counts, writes and timer navigation. Native S7 and S8 sessions use the
separate vendor test. The embedded Mock reports HTTP 500 for its Wi-Fi
status. Both UIs stop after four attempts and offer Reload. The separate
admin workflow verifies that failure before providing a connected Wi-Fi
response for the diagnostics and update checks. The paired video sample compares row 41 after an
HTTP 503 with JSMpeg. The Rust decoder tests also check all 12 full frames
against independently generated JSMpeg hashes. Map hashes use Skia.

The extra cases use real timers. Cache eviction takes five minutes and
device polling covers the one-minute statistics and five-minute maintenance
intervals. The camera consent check includes a minute of focused time.
To serve the release with disposable settings from `rust/browser`, run

```sh
env -i TMPDIR="$PWD/target" PORT=8080 VALETUDO_ASSETS="$PWD/target/assets" ../app/target/debug/valetudo
```

Open `http://127.0.0.1:8080/`. Keep the assets and `./api/v2` on the same
origin, with the Wasm MIME type and a trailing slash on a path prefix.
The module uses top-level await. The [local Rust package](../PACKAGING.md)
now embeds this UI. The original npm entry points remain unchanged.

## Differences and limits

* Happy DOM supplies browser APIs and Skia draws test canvases. Native page
  layout, Material transitions, physical touch, GPU compositing, audible
  output, download dialogs and authentication prompts remain unverified.
  Chrome and Playwright WebKit exercised desktop and mobile layout, hit testing,
  SSE, navigation and commands with isolated profiles. Firmware-specific behavior used synthetic responses.
* Map expansion retains the 16-megapixel budget. Camera playback targets
  MPEG-1 I/P frames, with a 2 MiB PES limit and a 4,194,304-pixel frame
  limit. Noise, display timing and worker fallback can differ.
* Release notes recognize bare HTTP links, www addresses, email and selected
  formatting tags. Unsafe HTML stays escaped. The comparison checks links,
  code spans, emphasis and disclosure widgets against React Markdown.
  Dependency versions retain API order. Environment names use JavaScript
  string ordering. Unstructured logs have a plain text fallback.
  Timer labels preserve whole Unicode scalars, and excessively large
  iteration ranges are rejected.
* Two previously implemented extensions go beyond the original route UI.
  Map Options includes listing and restoring saved snapshots on supported
  devices. Valetudo Options can export four public settings groups. There
  is no original SSH editor or settings-file import page. No such endpoints
  were added. The seasonal media attribution caveats in
  [THIRD_PARTY.md](THIRD_PARTY.md) still apply.

## Local results · 2026-12-14

* All 94 native Rust tests passed. Formatting, native and wasm32 Clippy
  with warnings denied, strict Rustdoc and the locked release build passed.
  Native tests include the original tracker comparison. The map reference
  and 12-frame JSMpeg checks passed.
* Two release builds had identical SHA-256 lists for all 83 files. The
  bundle check passed. A separate loopback read of every file matched its
  local bytes and confirmed the JS and Wasm response types.
* The full DOM runner passed with 108 exact map comparisons across worker,
  local, limited-capability and failed-status scenarios. The four loopback
  simulator scripts passed, including authentication, provisioning settings,
  controls, maintenance, scheduling, diagnostics and simulated updates.
  The separate direct-camera, consent, polling and five-minute cache cases
  passed. The cache case observed a changed value after eviction and a
  cache hit on the page that stayed open.
* On the final release the paired production comparisons matched 15 visible
  drawer links, five connectivity links, 17 desktop and 19 mobile API
  responses, two movement events per profile and four light/dark RGBA hashes.
  Map backing sizes were 799 × 800 and 780 × 1440. These comparisons cover
  the simulator's exposed routes. Other features use synthetic fixtures.
* Repeated runs exposed timing sensitivity. One desktop run received an
  extra idle event in Rust. It recurred in the original UI, where the event
  trace showed the next five-second battery tick at 98% after the movement
  event. The first failure predates the trace and its cause is unconfirmed.
  The test still requires exactly four state events. A concurrent simulator
  run also timed out waiting for the Go To selection to clear. The final
  isolated DOM run passed end to end, including the destination and path at
  [2560, 2681], the admin failure cases and simulated restart. Run the paired
  comparisons and DOM suite sequentially. A later concurrent run also
  observed a frame mismatch during recovery from missing status. On
  another run, preparing the reference frame took long enough for the
  one-second status cache to expire. The test now prepares that frame
  before sending the recovery event and waits for the canvas to repaint.
  Three consecutive runs passed both pixel and request-count checks.
* Node emitted module-format and experimental-feature warnings. The original
  MUI timer dialog reported missing layout for its anchor in Happy DOM.
  The shell failure scenario intentionally returned HTTP 401.
