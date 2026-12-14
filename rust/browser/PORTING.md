# Browser entry point and shell

This crate builds an rlib and a Wasm cdylib. The browser runs the Rust start
function through wasm-bindgen's generated module. The only JavaScript in the
bundle is the unmodified generated binding. The loader uses a source-phase
Wasm import, so it needs a browser with support for that syntax. Serve it
over HTTP with the Wasm MIME type and its sibling files. Opening index.html
directly from disk is insufficient.

## Local build and simulator

For the standalone executable, use [the package build](../PACKAGING.md).
The following commands are for developing the browser separately.

Run these commands in rust/browser. The build expects the existing checkout
with the original locked npm dependencies, wasm32-unknown-unknown and
wasm-bindgen-cli 0.2.130 on PATH. In this checkout the CLI is in
../.overnight/tools/bin. The script reads public icons, SVGs and local fonts.
It does not build or import the old app.

```sh
export PATH="$PWD/../.overnight/tools/bin:$PATH"
export CARGO_HOME="$PWD/target/cargo"
./build.sh
env -u VALETUDO_CONFIG_PATH VALETUDO_ASSETS="$PWD/target/assets" PORT=8080 ../app/target/debug/valetudo
```

Open http://127.0.0.1:8080/ with the simulator binary already built by the
runtime workspace. Its default mock configuration is disposable. Keep the
API and static files on the same origin. Requests use ./api/v2 relative to
the document directory. This also works at a path prefix with a trailing
slash. The original npm entry point remains unchanged. The Rust server now defaults to the Rust UI.

## Where to extend the shell

| Frontend source | Browser implementation |
| --- | --- |
| index, App, SplashBoundary, RouterChoice, MainApp | src/web/mod.rs and setup.rs |
| AppRouter, ValetudoAppBar, nested routers | src/shell.rs, src/web/mod.rs and pages.rs |
| api/client and hooks | src/web/api.rs and live.rs |
| ProvisioningPage, WelcomeDialog | src/web/setup.rs |
| connectivity pages, ValetudoOptions | src/web/settings.rs |
| ValetudoEvents and event controls | src/web/notices.rs |
| HomePage, MobileControls, Log | src/web/dashboard, src/web/live.rs and web/shell.css |
| ValetudoAI, ValetudoBounce and Woodcock | src/web/chat.rs, src/web/chat, src/eliza.rs and src/web/copy/eliza.json |

A route owns one article. Keep the original Element across awaits and
check is_connected before writing shared controls. The document delegates
clicks by data-action. The named stream set in live.rs belongs to the active
route. Add a stream there to reuse its initial GET, cache and 500 ms grace
period on navigation. A newer stream snapshot takes precedence over a
late GET. The browser handles an EventSource in CONNECTING. CLOSED sources
are recreated with random delay up to 30 seconds and the last event ID.
Settings PUTs refresh server values, including redacted fields. HTTP Basic
authentication uses the browser's same-origin credentials. The shell persists the palette. The map also reads the existing live-map-mode
and April Fools activation preferences.

The update channel is blank and disabled while its initial settings request
is pending. Test the stored value after the control becomes enabled. The
`transactions` scenario in `tests/dom/setup.mjs` also checks the pending
state and rollback on a failed write. The document's shared cancel listener
covers the welcome dialog across configuration resets.

Live log appends reuse the cached string and existing rows. The viewer
keeps up to 256 KiB of UTF-8 text, including fetched history. On overflow
it rebuilds the visible rows from the newest 192 KiB, dropping incomplete
leading lines when possible. A single oversized line retains a valid UTF-8
suffix. This bounds retained history even if the server rotates files.
The browser still reads the full HTTP response before trimming it.

While history loads, the cache queues at most 2,048 events or 256 KiB
for overlap detection. If either limit is exceeded, the live snapshot
supersedes the pending history. Returning during a refresh displays the
cached log and joins the in-flight request. The log-window scenario
covers both navigation and rollover with a loopback SSE server.

## Shell checks

```sh
cargo fmt --all -- --check
cargo test --locked
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo clippy --locked --target wasm32-unknown-unknown --all-targets --all-features -- -D warnings
node tests/reference.mjs --check
tests/bundle.sh
npm ci --prefix tests/dom --ignore-scripts --no-fund --no-audit --cache "$PWD/target/npm"
tests/dom/run.sh
```

For standalone checkouts, point the controls and admin comparisons at an
original checkout with its frontend dependencies installed. The log-window
test only requires the DOM test dependencies and built assets.

```sh
node tests/dom/shell.mjs log-window
VALETUDO_ORIGINAL="$HOME/Valetudo" node tests/dom/admin.mjs logs
VALETUDO_ORIGINAL="$HOME/Valetudo" node tests/dom/admin.mjs race
```

Use Node 24 with source-phase imports. After building the assets, the DOM
tests execute those generated bindings and the actual Wasm under Happy DOM
and EventSource. They use real loopback HTTP with a synthetic server and the
Rust simulator. Map tests use Skia via @napi-rs/canvas and Node worker
threads via web-worker. These development dependencies stay out of the
served bundle. The expected
bootstrap failure test logs a 401. The CLOSED reconnect test can take up to
30 seconds. The simulator test enables Basic Auth only on a disposable
mock instance, verifies the challenge and redaction, and terminates it.

The optional `node tests/simulator.mjs` check launches headless Chromium
with an isolated profile under target and CDP pipes. Set CHROME to its
executable if necessary. This environment aborted the Chrome process.
The map tests supply canvas dimensions, input events and a 2D context.
CSS layout, browser-specific rasterization, native gestures and browser
authentication prompts still need verification in a real browser.

## Local results for 20-shell

Rust 1.100.1 passed formatting, native and wasm32 Clippy with warnings
denied, the documentation check and all 34 native tests. The menu test
compares paths, titles, parent paths and drawer order with ValetudoAppBar.
The original map reference check passed. Two consecutive release builds
had identical SHA-256 hashes for all 81 output files. The generated binding
and Wasm matched fresh wasm-bindgen output byte for byte.

Node 24 ran five synthetic scenarios plus the Rust simulator scenario.
These covered initial setup and reconfiguration, mapping and cleanup
confirmation, theme persistence, route and camera guards, credential
redaction, settings payloads, a stale GET racing SSE, closed and interrupted
stream recovery, cleanup, raw log appending, 401 retries, commit changes
and the Basic challenge. The mock map reached a raster width of 601.
The browser-specific limitations above still apply.

## Current coverage

See [STATUS.md](STATUS.md) for the route and ArchMe flow inventory,
the latest test results, remaining differences and simulator instructions.
The sections below record the individual porting stages in order.

## 21-map integration

The existing build command compiles the map and embeds six SVGs from
`frontend/src/map/structures/icons`. Serve `valetudo.js` and
`valetudo_bg.wasm` together. The same generated module starts the page and
the dedicated module worker. The worker needs no extra bootstrap script.
The page falls back to Rust rendering on the main thread if worker creation
fails or a request fails to complete within five seconds.

| Original source | Rust integration |
| --- | --- |
| BaseMap, LiveMapPage, SpectatorMapPage, RobotCoverageMap, EditMap | src/web/canvas/mod.rs, src/web/live.rs, src/web/pages.rs |
| MapLayerManager and its worker | src/web/canvas/worker.rs and src/render.rs |
| TouchHandler, gesture classes, BaseMap gesture methods | src/gestures.rs, src/web/canvas/input.rs and src/geometry.rs |
| Structure, map marker and label classes | src/web/canvas/markers.rs and src/icons.rs |
| Area, line and carpet classes | src/web/canvas/shapes.rs and src/edit.rs |
| ObstacleImage and ValetudogPlaceholder | src/web/canvas/input.rs and obstacle-fallback.svg.inc |

The route installs the canvas after its markup is connected. The API cache
supplies the GET and named MapUpdated SSE snapshots. The renderer reuses
the prepared geometry by nonce, transfers raster and lookup buffers from
the worker and decodes SVG paths concurrently. Map preparation still runs
in both contexts on a new nonce. Selection-only changes reuse path images.
One job runs at a time. Pan, pinch, hidden tabs and the 250 ms wheel timeout
defer snapshot replacement. Resize retains the transform. Navigation drops
listeners, cancels in-flight work and discards the old viewport.

The dashboard uses `canvas::pending_action()` to guard a full cleanup when
rooms, zones or a destination are selected. `Host::tap` and `Host::contact`
route input to client structures before moving the viewport. The renderer
owns display and selection. The map action module submits commands and
updates the controls when the response arrives.

### Map comparison checks

After the shell build and the test dependency installation above, run
the following commands from rust/browser. The working directory inside
the subshell lets Node resolve the same relative worker URL as a browser.

```sh
(cd target/assets && node ../../tests/dom/map.mjs && node ../../tests/dom/map.mjs local)
node tests/dom/simulator.mjs
```

The map scenarios run the generated release Wasm with and without a module
worker. Each compares 50 complete RGBA frames against the checkout's
TypeScript layer processor, path drawer, structure manager and individual
drawing classes on the same Skia surface. The test oracle strips imports,
links the original SVGs and excludes the obstacle tap JSX. It supplies the
expected transforms, editor filters and selection to those classes.
The tests drive the actual Wasm listeners through mouse, touch, wheel,
resize, visibility, navigation and SSE events. They also check worker
buffer delivery, cache reuse, malformed and empty maps, retry, obstacle
image errors, selection and cleanup confirmation. The simulator check
requires nontransparent pixels on an 800 by 600 canvas.

The port retains the five CSS pixel tap threshold, first-move transition,
pinch-to-pan handoff, directional zoom limits and first carpet tile across
DPR changes. A simultaneous two-finger release clears active input so
updates can resume. Canceled taps do not select a room. Coincident pinch
points avoid division by zero. Unexpectedly large curtain and ramp loops
are bounded at one million samples and 100,001 arrows. Above 4,096 pixels
the robot rotates directly on the main surface. Empty rasters avoid zero
sized ImageData. Normal map geometry still uses the limits below.

## Browser map computations

This independent Cargo workspace implements the computational part of
`root.ui.maps.render` in `../research/archme.json` and the associated geometry
from `root.ui.maps.canvas`, `root.ui.maps.live` and `root.ui.maps.edit`.
The web-sys host calls this library from src/web/canvas through src/web/live.rs.

## Calling from a view

1. Deserialize a frontend map snapshot into `Map` using Serde. Call
   `Map::prepare` once per nonce. Keep the resulting `PreparedMap` across
   selection and theme changes. Call `Selection::reconcile` when replacing it.
2. Supply the backing canvas dimensions to `fit` on initial mount. Preserve the
   returned `Transform` on resize. Choose `Dpi::Unscaled` for the frontend's
   Safari path or `Dpi::Device(device_pixel_ratio)` elsewhere.
3. Call `render(palette, selection.ids())`. Put the frame's RGBA bytes into
   an ImageData of its width and height at its left and top offsets on a
   cleared layer of `canvas_size()`. Skip empty frames. Draw this layer under
   the map transform with smoothing disabled.
4. Draw images from `path_data_url` in `View::path_styles()` order under the same
   transform. Then draw `overlays(view)` in screen space, projecting their
   vertices with `Transform::apply`. Marker transforms from `Overlay::icon`
   already include projection. Keep `editable(view)` shapes separate so
   incoming snapshots do not overwrite unfinished edits.
5. Convert client positions with `Dpi::relative`. Give active editor objects
   and obstacle icons first chance to intercept taps. In room selection
   mode, pass the canvas point and transform to `Selection::tap`. The lower
   level `Frame::segment_at` expects absolute **map pixels**. Convert final
   target points and edit vertices to centimetres with `pixels_to_cm`.

The host owns browser APIs, input event sequences, image decoding, paint calls,
font measurement, worker messages, caching, robot status checks and API requests.
Room membership comes from the supplied layers. Splitting and merging rooms
remain robot operations.

## Source and test mapping

| Original frontend code under src | Rust API | Native coverage |
| --- | --- | --- |
| api/RawMapData, api/mapUtils.preprocessMap | Map, Layer, Entity, Map::prepare | preprocessing_respects_version_and_explicit_pixels, malformed_inputs_fail_before_rendering |
| map/MapLayerManagerUtils.PROCESS_LAYERS, colors, utils/colors | PreparedMap::render, Palette::fill, Material::accent, segment_color | process_layers, sampled_graph_and_fifth_color |
| map/MapLayerManager.getIntersectingSegment, BaseMap.updateState, LiveMap and EditMap taps | Frame::segment_at, Selection | segment_graph_labels_and_hit_testing, room_order_survives_redraw_and_editor_limits |
| map/BaseMap, utils/helpers, Canvas2DContextTrackingWrapper | PreparedMap::fit, Transform, Dpi | base_map_fit_scroll_and_dpi, tests/geometry.rs |
| map/StructureManager, structures/map_structures | cm_to_pixels, pixels_to_cm, overlays, labels, icons | structure_manager_coordinate_conversions, stable_overlay_order_and_editor_filters, marker_anchors_rotation_and_mipmap_tiers |
| map/PathDrawer, utils/simplify_js, RobotCoverageMap | path_svg, path_data_url, path::simplify, View::path_styles | path_drawer, simplify_js_both_quality_modes, coverage_and_restriction_passes_exclude_predictions |
| map/structures/client_structures | edit::Shape, editable, line_hit, polygon_hit, snap_line, snap_ramp | client_structure_post_process, ramp_polygon_edges_and_interior, tests/geometry.rs |

No original map unit tests were present in frontend. The nine tests in
`tests/parity.rs` use `tests/reference.json` generated by Node 24 running
the actual TypeScript calculations on synthetic inputs. The generator strips
imports and substitutes a recording scale/translation context and simple
label constructor for DOM-dependent parts. It compares 32-bit FNV-1a
digests of RGBA and lookup buffers for 54 material/theme/selection cases,
five graph sampling resolutions, SVG markup, both simplification modes,
room positions, hit results, transforms, coordinate conversions and snaps.
Run `node tests/reference.mjs --check` to detect frontend drift. Omit
`--check` to regenerate after reviewing a frontend change. Node is optional
for ordinary Rust tests.

## Compatibility details

- The graph samples actual segment coordinates in 30 cm steps, sees across
  empty cells, and preserves source order on degree ties. The Rust scan tracks
  both axes together and only allocates the sampled rectangle.
- Dark background and accent colors retain the frontend's dependence on
  light colors. Pixel textures use the original absolute coordinates.
- Hits retain the inclusive check before rounding, including possible
  wrap to the next row at the right edge. Lookup bytes saturate at 255.
  The tracking wrapper's unusual horizontal scale calculation is preserved.
- Invalid bounds, incomplete geometry and nonpositive scales return errors.
  Decoded layer pixels combined and the cropped raster each have a limit of
  16,777,216 pixels to bound wasm32 allocations. Zero-sized results have a
  zero origin. Degenerate viewport fits and singular inverses return None.
  Sampling uses a minimum stride of one for pixels larger than 30 cm.
  If a graph needs a sixth color, rendering reuses purple.
- SVG numbers use Rust decimal formatting, which can differ in spelling
  for extreme values and negative zero. Path reduction uses an explicit
  stack and preserves the frontend's adjacent-input radial filter.
  Label truncation replaces a split UTF-16 surrogate with U+FFFD.

## Verification

The following checks passed locally with Rust 1.100.1 and Node 24.22.1.
These checks cover the map library. See the shell checks above for Wasm execution.

```sh
node tests/reference.mjs --check
cargo fmt --all -- --check
cargo build --locked --offline
cargo test --locked --offline
cargo clippy --locked --offline --all-targets --all-features -- -D warnings
cargo build --locked --offline --lib --target wasm32-unknown-unknown
cargo build --locked --offline --release --lib --target wasm32-unknown-unknown
RUSTDOCFLAGS="-D warnings -D missing-docs" cargo doc --locked --offline --no-deps
```


## 22-controls

The Home route and `#/robot/manual_control` run in the same Wasm module as
the map. No extra runtime dependencies are needed. Use the build and simulator
commands at the top of this document. Only the test harness reads React,
TypeScript or JSMpeg code. The server needs to keep the attribute event stream
and any enabled camera stream open as independent HTTP responses.

| Original under frontend/src | Rust implementation | Verification |
| --- | --- | --- |
| HomePage, controls/ControlsBody, MobileControls, ControlsCard | src/web/dashboard/mod.rs and web/shell.css | dashboard and layout scenarios |
| BasicControls, RobotStatus, Attachments, CurrentStatistics, utils | src/controls.rs and src/web/dashboard/mod.rs | native button and statistics tests, React card comparisons, both map runs |
| PresetSelection, presetUtils, useCommittingSlider | src/controls.rs and src/web/dashboard/presets.rs | native order test, dashboard, concurrent and feedback |
| Dock, useFeedbackPending | src/controls.rs and src/web/dashboard/dock.rs | native action matrix, dashboard, standard and feedback |
| ManualControl, manual_control/* | src/controls.rs and src/web/manual.rs | vector test, standard, high, errors, unsupported and simulator |
| api/client, api/hooks, RobotOptions locate action | src/web/api.rs, src/web/pages.rs and src/web/dashboard/mod.rs | original client request comparisons, simulator |
| DuststreamCanvas in ManualControl, JSMpeg TS demuxer, MPEG1Video, software renderer and CRTCompositor | src/video and src/web/video.rs | video-reference, native decoder tests and video scenario |

### Interaction details

* Keep the basic buttons, sliders and dock actions mounted while processing
  StateAttributesUpdated. The renderer owns their disabled state. The route
  cancels feedback timers, manual listeners, sampling and video fetches when
  navigating away. The SSE cache still has its original 500 ms grace period.
* The capability list controls the cards. Model details control attachment
  and dock component visibility. The original fallback status is error when
  an otherwise valid attribute snapshot lacks a StatusStateAttribute.
* A pending map selection opens the full-cleanup confirmation. Both accept
  and cancel are tested. Pending actions include zones and points. The basic
  command path only sends full-cleanup requests.
* A custom preset can be displayed but is excluded from the sorted marks.
  During a drag the preview persists until the adopted index changes or
  five seconds pass. Clean and dry need a docked robot and attached mop.
  The dock uses the literal state pause. Mop feedback waits up to 25 seconds.
  Empty uses trigger and does not await a dock transition.
* Command refreshes supersede older GETs and yield to newer SSE data.
  Explicit API reads revalidate HTTP cache entries. This matters for the
  simulator's ETags on manual enable state. The query cache still controls
  read cadence. Current statistics poll every 30 seconds and manual state
  every 10 seconds while visible.
* High-resolution control takes precedence. Its initial mode is joystick.
  Standard control starts on D-Pad and checks supportedMovementCommands.
  Pointer events cover mouse, touch and pen. Keyboard input accepts WASD
  and arrow keys. A movement begins immediately, repeats every 250 ms and
  coalesces to one pending sample. Only high-resolution control sends a
  zero vector on release. Movement request failures are silent as in the
  source. Mode switches and blur release input. Hiding the page, disabling
  and leaving the route discard unsent movement.
* The preview checks DuststreamingCapability, the enabled configuration
  and the advertised dimensions. It renders the original unavailable-camera
  artwork when Duststreamer is absent. Otherwise a streaming fetch feeds the
  Rust MPEG-TS decoder. The display retries after three seconds and aborts
  the stream on unmount. Standalone and spectator pages use the same player.
  Route teardown in `live::mount` calls `video::unmount()` for all three views.

### Reproduce control checks

From rust/browser after the build and test dependencies described above,
run the shell checks plus the JSMpeg reference check. The full DOM runner
includes all control profiles and the disposable simulator. To isolate
one scenario use, for example, `node tests/dom/controls.mjs concurrent`.

```sh
node tests/video-reference.mjs --check
tests/dom/run.sh
```

The React reference renders ControlsBody with synthetic query results and
an inactive mutation state. It compares whitespace-normalized card text,
button availability, slider indices, ranges and mark paths across nine
snapshots. The original axios client records command payloads in memory.
The Wasm tests send real HTTP requests to a loopback listener. The layout
test uses computed CSS in Happy DOM at 375, 750 and 1200 pixels. The tests
also exercise real feedback deadlines, API failures, overlapping refreshes,
delayed movement replies, disabled controls and unsupported routes.

The camera fixture is a synthetic 96 by 64 MPEG-TS sequence. To reproduce
its generation in an empty output path use the following FFmpeg arguments.

```sh
ffmpeg -nostdin -f lavfi -i 'testsrc2=size=96x64:rate=25' -frames:v 12 \
  -vcodec mpeg1video -g 8 -bf 0 -threads 1 -f mpegts tests/camera.mpegts
```

The native comparison uses the original software renderer's RGBA hashes
for 12 frames at five input chunk sizes. The Wasm video test checks loss of
signal, retry, acquisition, a full unobscured scanline and connection teardown.
The player targets Duststreamer's MPEG-1 I/P video on stream ID 0xe0, with
one picture per video PES, a 2 MiB PES limit and at most 4,194,304 pixels.
It uses a 2D canvas, a 33 ms presentation interval and generated snow.
GPU compositing, noise texture and display timing can differ from JSMpeg.
There is no audio decoder. Real devices, browser-native pointer capture,
font rendering, full Material styling and hardware video performance remain
unverified. No original frontend tests for these components were present.

### Local results for 22-controls

The final run passed all 45 native tests and 17 integration scenarios
(five shell scenarios, two map modes, nine control profiles and one Rust
simulator). Both map modes matched 32 original RGBA frames each. The
simulator verified all three preset types, start, pause, stop, return to
dock, manual enable and disable, and a 30-degree clockwise change in its
map entity after keyboard input. The simulator exposed a stale ETag response
on the first manual state read after enabling. Explicit HTTP revalidation
fixed the issue. The 401 in the shell failure scenario is intentional.

Formatting, locked offline native and Wasm builds, both Clippy targets
with warnings denied, strict Rustdoc, both reference checks and the bundle
comparison passed. Rebuilding preserved the hashes of the generated module,
Wasm, stylesheets and SVG files. The original checkout's node_modules and
the existing tests/dom dependencies were used.

## 23-edit integration

The browser implements the `root.ui.maps.live` and `root.ui.maps.edit`
flows in the local architecture snapshot. It reuses the existing map worker,
canvas, cache, SSE subscriptions and route guards. The robot remains
responsible for room topology, cleaning and durable settings.

| Original frontend source | Rust implementation | Verification |
| --- | --- | --- |
| map/LiveMap, LiveMapModeSwitcher and live_map_actions | src/editor/mod.rs and src/web/canvas/actions.rs | Mode order, preference fallback, iterations, busy states, long press and pending cleanup in editor/tests.rs and tests/dom/edit.mjs |
| map/EditMap, SegmentActions | src/editor/mod.rs and src/web/canvas/actions/panel.rs | Dock gating, ordered join, split, rename and supported floor materials |
| BaseMap and client_structures | src/edit.rs, src/web/canvas/input.rs, shapes.rs and markers.rs | Mouse and touch motion, capture, release snapping, overlapping objects and full RGBA comparisons |
| VirtualRestrictionActions and MapAnnotationActions | Editor::reload, Editor::command and Host::complete | Source-order drawing, grouped payloads, clearing, refresh, save and nonce changes |
| api/client and api/hooks | src/web/api.rs and src/web/canvas/actions.rs | Loopback requests compared with original client methods using the test-only axios adapter |
| options/MapManagement, api/mapUtils | src/web/pages.rs, setup.rs, maps.rs and editor::export | Confirmation cancellation, mapping pass, reset, persistence and Blob contents compared with preprocessMap |

The dashboard restores `live-map-mode` only if the current robot supports
it. A mode switch clears pending work. Within a mode, clearing a selection
keeps its iteration count. Hold the action button for 500 ms to inspect the
MQTT or REST body without dispatching it. Single taps replace the go-to
target. A zone starts at the current viewport center. Tap a shape to
activate it, drag its body to move it and use the corner or endpoint handles
to resize, rotate or delete it. Client interception stops at the first hit,
so an active shape later in insertion order can remain active.

On the segment page a cutting line prevents room selection changes until
it is deleted or cleared. The restriction and annotation pages retain the
draft across ordinary map events. Refresh restores the latest displayed
snapshot. Save sends the entire collection, including empty collections.
A successful save requests a reload on the next distinct map snapshot.
The API floors coordinates after multiplying by pixel size. The editor
groups regular restrictions before mop restrictions, then uses separate
arrays for walls and restricted zones. Annotations use a bare array ordered
by threshold, curtain and ramp.

Successful editing and cleaning requests refetch attributes. A failed write
keeps the selection. A reply from a prior route or target mode cannot
clear the new draft. The shared cache applies its normal retry policy to
attribute reads. Map actions accept successful HTTP statuses except for
material changes, which require 200 as in the original client. The export
expands compressed version 2 layers and retains fields outside the renderer
schema. The expansion budget is 16 megapixels. JSON object key order and
the timing of browser download cleanup can differ.

### Checks

Run the shell checks above after building the bundle. For a focused rerun
with existing test dependencies, use the following commands.

```sh
cargo test --locked --offline --lib editor
./build.sh
(cd target/assets && node ../../tests/dom/map.mjs && node ../../tests/dom/map.mjs local && node ../../tests/dom/map.mjs limited)
node tests/dom/simulator.mjs
```

The full map scenarios run Wasm both locally and in the worker with the
same synthetic data. Each compares 17 requests and 50 full frames. The
limited profile exercises property retries, unsupported features, a name
containing HTML punctuation and two additional HiDPI frames. The disposable
simulator verifies that zone cleaning succeeds and the robot and path end
at the selected point. Its mock map has no room layers, so room editing,
restrictions and annotations use synthetic loopback responses.

The action strip uses the browser shell's native HTML controls and dialogs
with local SVGs. Help copy is condensed. Popup positioning, transitions,
keyboard focus, native touch behavior and final download placement need a
real-browser comparison. Happy DOM supplies the events, Skia paints the
canvas, and the download test captures a local Blob without saving user
files. No device or remote service is involved.

### Local results for 23-edit

The locked offline runs passed 55 native tests, including 10 editor cases,
and 18 DOM scenarios. The map profiles matched 102 full frames in total.
Both full profiles matched the original client for all 17 submitted
requests and the exported map matched the original preprocessing function.
The Rust simulator accepted a zone and reached (2560, 2681) cm with a
matching final path point. Formatting, native and Wasm builds, both Clippy
targets with warnings denied, strict Rustdoc, map and video reference
checks and generated bindings passed. Two release builds matched across
81 asset hashes.

During verification, the DOM harness did not match the enabled button
selector and preserved angle bracket entities in a prefilled name.
The browser now checks the disabled attribute directly and assigns the
input value through the DOM. A multi-object comparison exposed the
original first-hit behavior. The test now replays those taps through the
TypeScript client structures and separately checks each isolated shape.

## 24-device integration

Use the same release build and same-origin asset hosting described above.
The browser consumes the existing capability list and API v2 endpoints.
The device routes require no new server-side UI code or application scripts.

| Source | Browser implementation | Main checks |
| --- | --- | --- |
| RobotOptions.tsx, api/client.ts, api/hooks.ts | src/device.rs, src/web/device/options.rs and mod.rs | full, limited, empty, errors, feedback |
| capabilities/SystemRobotOptions, Speaker, DoNotDisturb, VoicePackManagement | src/web/device/system.rs | full, errors, feedback, simulator |
| capabilities/Quirks | src/web/device/options.rs | full and errors |
| Consumables, utils, ValetudoEventControls | src/device.rs, src/web/device/care.rs, src/web/notices.rs | full, maintenance, errors, polling, simulator |
| TotalStatistics, StatisticsAchievements, utils | src/device/awards.rs, src/controls.rs, src/web/device/stats.rs and ribbon.svg.inc | full, polling, simulator |
| Duststream, SpectatorMapPage, DuststreamingListMenuItem | src/web/video.rs, src/web/live.rs, src/web/settings.rs and web/shell.css | video, directVideo, unavailable, invalidVideo, consent and map |
| MapSnapshotCapabilityRouter, RoborockMapSnapshotCapability | src/web/device/care.rs and src/web/pages.rs | snapshot, full, errors |

### Contracts and behavior

* Open `#/options/robot` to see supported settings. The six selectors read
  both state and properties. Each accepts only values advertised by that
  capability. The twelve switches send enable or disable. Each fieldset
  locks independently and reads back the result after a successful command.
  Quirk IDs and options stay opaque. The page sorts titles using the browser
  locale. A successful write reloads the complete list.
* `#/options/robot/system` requires both speaker capabilities for the volume
  and test controls. DND inputs show local time and a UTC summary. Applying
  preserves the original configuration metadata. The voice form validates
  HTTP and HTTPS URLs before sending the download command. Hash and language
  formats are firmware-specific. The browser polls ongoing operations every
  second and sends the URL only to Valetudo.
* `#/robot/consumables` joins state by type and subtype in advertised order.
  Reading units determine the displayed value. Metadata determines the bar,
  including when the simulator reports mop life in minutes and advertises
  percent. Reset uses the optional subtype path and requires confirmation.
  A reset from the events panel invalidates consumable state as well.
  `#/robot/total_statistics` uses the dashboard's unit formatting and the
  original 25 thresholds. Unearned titles stay hidden. Visible pages poll
  total statistics every minute and consumables every five minutes.
* `#/robot/camera` and `#/options/map_management/spectator` require an
  enabled Duststreaming configuration. They fetch video only when the
  streamer is installed. Resizing keeps the decoder and connection alive.
  The spectator overlay cycles through four sizes and fullscreen. At a
  viewport aspect ratio of 3/5 or narrower, the page stacks map and video.
  The standalone view toggles fullscreen on click. Escape exits fullscreen.
* The checkout declares MapSnapshotCapability but has no React restore
  screen. The added Saved maps section on `#/options/map_management` follows
  the actual router. GET returns an array of snapshots. Restore confirms
  the selected ID and timestamp, checks them against the active list, then
  PUTs `{"action":"restore","id":"…"}` to the same capability and refreshes
  the map and list. The router exposes no create, delete or rename command.
  Firmware map persistence, reset and mapping pass remain separate.

### Reproduction and limitations

Run the following from rust/browser with the build environment and locked
test dependencies described at the top. The main device profiles are
included in tests/dom/run.sh. The last two checks use real intervals and
take about one and six minutes respectively.

```sh
cargo test --locked --lib device
./build.sh
tests/bundle.sh
tests/dom/run.sh
node tests/dom/device.mjs directVideo
node tests/dom/device.mjs consent
node tests/dom/device.mjs polling
```

The full profile renders the original React settings against the same
synthetic query snapshots, captures the original component props and
compares the live Wasm controls. It checks original consumable labels and
bars, statistic values and award dialogs. The test-only axios adapter
records the checkout's TypeScript requests for comparison. Additional
profiles exercise malformed metadata, failed writes, unsupported features,
TTL behavior, delayed replies, HTML punctuation, movie stream cleanup and
the narrow layout. The disposable simulator drives real requests against
MockValetudoRobot, including its timed voice transition. It has no camera,
saved maps or vendor quirks. Those cases use synthetic loopback servers.

Material animations, exact native control layout, touch input on physical
devices and real camera performance remain unverified. Existing MPEG-1
limits from item 22 apply. The manual setup notice is condensed. The port
does not install the streamer. Hardware, firmware-specific voice packs and
map recovery on real robots were outside the test scope.

### Local results for 24-device

All 63 native tests passed, including seven device contract tests and a
device routing test. Both Clippy targets, strict Rustdoc, formatting,
the TypeScript map reference and the 12-frame JSMpeg reference passed.
All 81 assets had matching SHA-256 hashes across consecutive builds.
Fresh wasm-bindgen output matched the served module and Wasm.

The regular DOM runner passed 28 scenarios. The direct camera navigation,
focused consent countdown and production polling checks passed separately.
The full device scenario matched the original React props for 18 settings
and the original axios client for 25 writes. The consent test matched both
camera configuration writes. Saved map restores were checked against the
router contract. The simulator completed its timed voice transition and
accepted DND, speaker, key lock, carpet sensor, dock interval and consumable
commands. Map regression checks retained all 102 exact frame matches.

Happy DOM initially selected the wrong item from parsed option markup and
preserved some HTML entities inside attributes. Creating option elements
and setting current values via DOM properties resolved both failures.
The narrow viewport test also caught a dropped CSS media rule. The final
run passed the original comparisons and the portrait layout check.

## 25-setup integration

Use the browser build environment above. Keep the independent workspace
and its Cargo.lock. The Rust browser uses the original same-origin API v2
paths. The only production JavaScript is wasm-bindgen output. The two
additional files under target/assets/files are the original robot model
and XM track. The build runs gzip to decompress them locally. See
THIRD_PARTY.md for the authors and license information. Serve all of
target/assets, including files/, from the same origin as the API.

| Frontend source | Rust implementation | Checks |
| --- | --- | --- |
| ConnectivityOptions, AuthSettingsPage, NetworkAdvertisementSettingsPage | web/pages.rs, web/settings.rs and web/api.rs under src | settings, transactions, errors, simulator |
| MQTTConnectivityPage and utils | src/connectivity.rs and src/web/settings/mqtt.rs | connectivity unit tests, settings, errors, transactions, setup-simulator |
| MQTTStatusComponent, NTPConnectivityPage, WifiConnectivityPage | src/web/settings/status.rs, src/web/settings.rs | settings, limited, polling, errors, setup-simulator |
| RouterChoice, ProvisioningPage, WelcomeDialog | src/shell.rs, src/web/setup.rs, src/web/mod.rs | wifi, shell, fallback, provision |
| ValetudoOptions and list_menu | src/web/settings.rs, src/web/copy | settings, transactions, consent, setup-simulator |
| Help, HelpDialog, Analytics, UpdaterHelp, map help | src/web/pages.rs, maps.rs, live.rs, copy and web/shell.css | setup-copy, settings and both full map profiles |
| ValetudoActivation, ValetudoAI, BaseMap, XmPlayer | src/web/activation.rs, activation/overlay.rs, chat.rs, canvas/mod.rs and src/xm.rs | license, activation, tests/xm.rs |

### Contracts

* Open `#/options/connectivity` for the five original links. Wi-Fi
  depends on WifiConfigurationCapability. Embedded disconnected robots
  see provisioning. A connected status bypasses it for the session.
  Successful provisioning and reconfiguration have separate dialogs.
  The mock robot advertises read-only Wi-Fi. The writable path uses the
  same WPA2 body on synthetic loopback routes.
* The MQTT editor preserves all four private fields, including literal
  `<redacted>` values. A blank HTTP Basic password has different semantics.
  The browser sends it verbatim. A successful PUT clears submitted secrets
  while waiting for the readback, even during an authentication challenge.
  An intervening edit owns its own field. The browser never stores submitted
  credentials in local storage or interpolates them into HTML.
* Topic and identifier filtering, one outer slash per side, hidden optional
  selections, server-side numeric validation and NTP millisecond conversion
  follow the original controls. MQTT and NTP status polling leaves unsaved
  values alone. Refresh and retry use the same endpoints as initial load.
* `#/options/valetudo` includes the friendly name, update channel, analytics,
  restore action and capability-dependent camera consent. Restore invalidates
  settings, refreshes active information and reopens welcome when applicable.
  The standalone mock rejects a factory restore. The success path uses a
  disposable loopback fixture.
* The April 1 dialog is also reachable with the original `aprilfools`
  prompt in the AI Assistant. Cloud activation is a local joke. No request
  goes to a licensing service. The Rust renderer and mixer use the supplied
  model and music. The mixer implements the XM features in that track.
  It schedules stereo buffers through Web Audio.
* There is no SSH settings page, SSH client call or SSH router in this
  revision. Updater help contains the original manual-update SSH guidance.
  Item 27 covers the updater workflow itself.

### Reproduce

Run from rust/browser with the checkout's installed Node dependencies,
the test dependencies in tests/dom and the existing simulator binary.
The XM integration test runs the original offline TypeScript mixer via
Node as its oracle.

```sh
export PATH="$PWD/../.overnight/tools/bin:$PATH"
export CARGO_HOME="$PWD/target/cargo"
export CARGO_NET_OFFLINE=true
cargo fmt --all -- --check
cargo test --locked
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo clippy --locked --all-targets --all-features --target wasm32-unknown-unknown -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps
./build.sh
tests/bundle.sh
node tests/dom/setup-copy.mjs
for scenario in settings provision limited errors transactions polling license activation
do
    node tests/dom/setup.mjs "$scenario"
done
node tests/dom/setup-simulator.mjs
node tests/dom/device.mjs consent
```

For broader regression coverage use `tests/dom/run.sh`,
`node tests/reference.mjs --check` and `node tests/video-reference.mjs --check`.
The consent check takes about a minute. The main DOM runner includes the
setup profiles and both disposable simulator tests.

### Verification and gaps

* 70 native tests passed. Formatting, strict Rustdoc, both Clippy targets,
  release Wasm, generated bindings and both existing reference checks passed.
  Two consecutive builds matched across all 83 output hashes.
* Eight setup profiles matched 20 submitted requests with the TypeScript
  client. The original React Markdown renderer matched eight help and
  privacy texts. The simulator checked four MQTT redactions before and
  after an unrelated edit, NTP conversions, discovery, channel, friendly
  name, Wi-Fi, onboarding and both local asset responses.
* The Rust mixer matched 384,000 channel samples within 0.00001 of the
  checkout's player across 750 blocks. Happy DOM and Skia tested the timed
  animation, manual input, mute control, exit, stored flag and replay.
  Physical audio, native browser prompts and precise Material layout and
  transitions remain unverified.
* The combined DOM run encountered a timeout waiting for the simulator's
  first painted map. The same assertion passed on isolated reruns. All
  scenarios passed when run by group, including 102 exact frame comparisons.
  No timeout or expected result was relaxed. The tests use loopback and
  synthetic values. No hardware or external service was used.

## 26 — Weekly timers, notifications and maintenance

The timer page is available at `#/valetudo/timers`. The shell's bell opens
the event inbox on every page. The consumables page at `#/robot/consumables`
requires ConsumableMonitoringCapability. Keep the generated assets and
`./api/v2` on the same origin as described under Local build and simulator.

| Original source under frontend/src | Rust implementation | Checks |
| --- | --- | --- |
| valetudo/timers/TimerUtils.ts, Timers.tsx, TimerCard.tsx | src/schedule.rs, src/web/timers.rs | native schedule tests, editor, limited, mobile, transactions |
| TimerEditDialog.tsx, PreActionControls.tsx, ActionControls.tsx, presetUtils.tsx | src/web/timers/editor.rs, src/controls.rs | interactive, editor, layout, failure, races |
| components/ValetudoEvents.tsx, ValetudoEventControls.tsx, utils.ts | src/web/notices.rs, src/web/mod.rs, src/schedule.rs | notifications, failure, transactions, scheduled |
| robot/Consumables.tsx, ButtonListMenuItem.tsx, ConfirmationDialog.tsx | src/device.rs, src/web/device/care.rs, src/web/device/mod.rs | full, maintenance, resets, polling |
| api/client.ts and api/hooks.ts | src/web/api.rs | original client comparisons and both simulator modes |

* GET `/timers` retains the response order of the UUID keys. GET
  `/timers/properties` selects the offered actions and pre-actions. A new
  timer starts enabled at 06:00 local time on weekdays. A card shows both
  local and UTC time, with weekdays in local time. Save uses the current
  offset and rotates the weekday numbers across midnight. The server owns
  all execution and stores UTC. The weekly schedule does not track DST.
* The editor keeps its draft separate from the cached list. The wide
  weekday group retains the last selected day. The narrow checkboxes can
  clear all days, matching the original even if the server rejects that
  submission. Pre-actions retain selection order. A changed preset moves
  to the end. Disabled or unselected presets are omitted. Optional segment
  defaults remain absent until edited. A removed segment can still be
  seen and removed from an existing timer.
* POST `/timers`, PUT or DELETE `/timers/{id}`, and PUT
  `/timers/{id}/action` with `execute_now` read back the list on success.
  Editing retains the original metadata. Execute and delete each require
  confirmation. Creation, modification and execute require HTTP 200.
  Deletion accepts any successful status. Each successful write makes a
  single readback. An error preserves the last snapshot and displays a
  message. Regular queries retain the shell's retry schedule.
* The inbox polls GET `/events` every 30 seconds while visible. It displays
  relative times, local timestamp titles, processed state and the original
  event-specific buttons. PUT `/events/{id}/interact` sends `ok`, `yes`,
  `no` or `reset` in the interaction field. A consumable alert can reset a
  part directly. A maintenance reset uses its confirmation dialog and
  shows progress only on the selected part. Both paths refresh the related
  state. The visible maintenance page polls every five minutes.

### Reproduce the checks

Run in rust/browser with the existing checkout dependencies and an already
built mock simulator. The test programs create loopback servers on ephemeral
ports. The simulator tests pass an isolated environment with temporary
settings to each child.

```sh
export PATH="$PWD/../.overnight/tools/bin:$PATH"
export CARGO_HOME="$PWD/target/cargo"
cargo fmt --all -- --check
cargo test --locked
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo clippy --locked --target wasm32-unknown-unknown --all-targets --all-features -- -D warnings
RUSTDOCFLAGS="-D warnings -D missing-docs" cargo doc --locked --no-deps
./build.sh
tests/bundle.sh
node tests/dom/setup-copy.mjs
for scenario in editor notifications limited mobile races queries transactions layout failure
do
    node tests/dom/schedule.mjs "$scenario"
done
TZ=Asia/Kathmandu node tests/dom/schedule.mjs interactive
for zone in UTC Pacific/Kiritimati America/St_Johns
do
    TZ="$zone" node tests/dom/schedule.mjs editor
done
for scenario in full maintenance resets
do
    node tests/dom/device.mjs "$scenario"
done
node tests/dom/schedule-simulator.mjs
node tests/dom/schedule-simulator.mjs scheduled
node tests/dom/device.mjs polling
```

The main DOM runner includes the short scenarios. The scheduled simulator
case takes about 125 seconds. It creates a timer for the next minute, waits
for the normal scheduler, observes the fan preset followed by cleaning,
and removes the timer. It also checks that the bell sees a second local
client's acknowledgment through polling. The device polling scenario takes
about six minutes. Neither test changes the clock.

The test-only React oracle mounts the original MUI editor, selects presets
and segments, changes the weekday, time and label, then compares the
original client's submitted request with the release Wasm request. It also
renders timer cards, segment lists and event rows from the original sources.
Happy DOM does not lay out MUI menu anchors and reports anchor warnings.
The resize check reattaches the same stylesheet to invalidate its cached
computed styles. Native time pickers, touch gestures, exact Material styling
and animation, and physical devices remain unverified. The label limit is
24 UTF-16 units. Rust drops a final character that would split a surrogate
pair. A malformed iteration range spanning more than 10,000 steps produces
a load error to bound DOM allocation. The existing source-phase Wasm import
requirement still applies.

### Verification on this checkout

* 77 native tests passed. Formatting, native and Wasm Clippy with warnings
  denied, strict Rustdoc, the release build, generated binding comparison
  and both existing reference checks passed.
* Ten scheduling DOM profiles passed with eight original GET comparisons
  and 25 original mutation comparisons. Additional editor runs passed under
  UTC, Pacific/Kiritimati and America/St_Johns. The interactive comparison
  used Asia/Kathmandu. These are process-local display zones.
* Both mock scheduling runs passed, including normal scheduler evaluation,
  a five-second preset delay, immediate execution, event polling, map
  rejection, dismissal and a consumable reset. The six-minute statistics
  and consumables polling check also passed.
* The combined DOM run passed through the setup profiles, then timed out
  observing a transient disabled selector in setup-simulator. The test
  now yields one microtask after dispatch so the Wasm mutation can start
  before polling. Its existing pending, completion and server assertions
  passed on three consecutive reruns. The scheduling portion passed as
  a separate group. A single uninterrupted full run remains unverified.

## 27-admin

The admin routes use the same shell, request cache and API v2 base path
as the other browser pages. No separate web server or client-side script
is required. See the ArchMe nodes `root.ui.admin.diagnostics` and
`root.ui.admin.updates`.

| Original source | Rust implementation | Offline comparison |
|---|---|---|
| SystemInformation.tsx, TextInformationGrid and RatioBar | src/admin/diagnostics.rs, src/web/admin.rs | diagnostics, polling, failure |
| Log.tsx, LogViewer.tsx, useSSECacheAppender and useLogLevelMutation | src/admin.rs, src/web/live.rs, src/web/api.rs | logs, race, failure |
| Updater.tsx, useUpdaterStateQuery and sendUpdaterCommand | src/admin/updater.rs, src/web/admin.rs | updater, polling, failure, admin-simulator |
| NTPConnectivityPage, NetworkAdvertisementSettingsPage, ValetudoOptions | src/web/settings.rs, src/web/settings/status.rs | settings, setup, setup-simulator |
| About.tsx, AboutText.ts and UpdaterHelp.ts | src/web/pages.rs, src/web/copy, web/shell.css | diagnostics, setup-copy |

* Robot and firmware information load independently of release information,
  host measurements and runtime details. The host and updater refresh every
  five seconds while visible. The runtime dialogs use the API response.
  The Rust simulator deliberately returns an empty environment. Dependency
  keys follow the sorted Rust JSON map, whereas Node uses insertion order.
  CPU bars also support the portable sampler's aggregate busy percentage.
* A LogMessage is a raw line. Search matches severity or multiline content.
  The viewer keeps older rows in place on unfiltered appends. A delayed
  history response merges with events received during the GET, ignoring
  overlapping complete lines. For a wholly unstructured simulator log,
  the viewer retains the shell's escaped plain text fallback.
* Checking is manual. The browser confirms download and apply separately,
  rejects stale confirmations and polls for progress. Changing providers
  invalidates the previous approval. Changelogs use pulldown-cmark with
  tables, strikethrough and task lists. The Rust renderer allows simple
  inline HTML formatting and checks link schemes. Arbitrary raw HTML and
  every remark-gfm extension are outside this renderer's coverage.
* The original backend backs up invalid configuration files during recovery.
  The checkout has no browser backup API or import action. The requested
  Settings Backup is a local JSON export of the four public editor values
  for friendly name, release provider, NTP and network advertisement.
  It omits credentials, MQTT, Wi-Fi, camera configuration, maps and timers.
  It requires four complete GET responses and performs no PUT. Re-enter
  those values through the individual editors. Restore Default Configuration
  retains its original confirmation and resets Valetudo to defaults.

### Offline verification

Use Node 24 with the existing dependencies, wasm32-unknown-unknown and
wasm-bindgen 0.2.130. Run from rust/browser. The simulator test needs a
current Rust app with the updatePeer fixture. To isolate this build from
other work, use a separate target directory and an offline Cargo cache
containing the app dependencies.

```sh
export PATH="$PWD/../.overnight/tools/bin:$PATH"
export CARGO_NET_OFFLINE=true
CARGO_HOME="$PWD/target/admin-cargo" CARGO_PROFILE_DEV_DEBUG=0 \
  cargo build --locked --manifest-path ../app/Cargo.toml --target-dir "$PWD/target/admin-app"
export VALETUDO_TEST_APP="$PWD/target/admin-app/debug/valetudo"
export CARGO_HOME="$PWD/target/cargo"
cargo fmt --all -- --check
cargo test --locked
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo clippy --locked --all-targets --all-features --target wasm32-unknown-unknown -- -D warnings
RUSTDOCFLAGS='-D warnings' cargo doc --locked --no-deps
./build.sh
tests/bundle.sh
node tests/reference.mjs --check
node tests/video-reference.mjs --check
node tests/dom/setup-copy.mjs
for scenario in diagnostics logs race updater settings backup polling failure
do
  node tests/dom/admin.mjs "$scenario" || exit 1
done
node tests/dom/admin-simulator.mjs
```

The admin tests render the checkout's React components and record axios
requests using an offline adapter. The released Wasm runs unchanged under
Happy DOM against a loopback HTTP and SSE server. The separate simulator
uses a temporary embedded MockValetudoRobot and a loopback provider. It
checks the updater's three-byte synthetic payload, simulated generation
change and update notification. It never downloads from GitHub or runs
the payload. The broader runner is `tests/dom/run.sh`.

For manual local integration, serve `target/assets` with the default mock
and open `http://127.0.0.1:8080/#/valetudo/system_information`.

```sh
env -i TMPDIR="$PWD/target" PORT=8080 VALETUDO_ASSETS="$PWD/target/assets" "$VALETUDO_TEST_APP"
```

The default mock disables updates. Use the automated fixture for the
full command sequence. The tests do not establish pixel-level Material
parity, native download UI behavior, or operation on hardware.

### Local results for 27-admin

* All 87 native tests passed, including ten admin tests. Formatting,
  native and Wasm Clippy with warnings denied, strict Rustdoc and the
  original map and video reference checks passed.
* The full DOM runner completed successfully. A separate final admin
  run passed all eight scenarios with 19 GET and nine PUT comparisons
  against the original client. The tests compare the React-rendered
  diagnostic text and ratio labels, structured log rows, updater states
  and controls. Eleven About, help and privacy texts matched.
* An early SSE event initially displaced the history response. The race
  test now passes with both early and overlapping events. The incremental
  append test also checks that previous rows keep their DOM identity.
* The prebuilt simulator lacked the updatePeer fixture. A separate
  offline app build under target/admin-app passed the complete mock update,
  live SSE, log level and restart checks. The 83 asset bodies served by
  loopback matched disk. Repeating the browser build produced identical
  SHA-256 hashes for all 83 files. The generated bindings matched an
  independent wasm-bindgen invocation.
* Node reported module-type and experimental TypeScript warnings. MUI
  reported missing layout for menu anchors in the original React timer
  test running under Happy DOM. No assertions were skipped for these.

## 28-ui-test — Release UI comparison

Run from `rust/browser` with Node 24, the existing `tests/dom` dependencies,
the original production build in `../../frontend/build` and the mock app in
`../app/target/debug/valetudo`. Set `VALETUDO_TEST_APP` to use another
local build of the same simulator. Both comparisons start fresh mock
instances with ephemeral loopback ports, separate temporary settings and
no inherited device configuration.

```sh
export PATH="$PWD/../.overnight/tools/bin:$PATH"
export CARGO_HOME="$PWD/target/cargo" CARGO_NET_OFFLINE=true
./build.sh
tests/bundle.sh
for profile in desktop mobile
do
  node --disallow-code-generation-from-strings --frozen-intrinsics \
    tests/dom/compare.mjs "$profile" || exit 1
done
tests/dom/run.sh
```

The paired test loads the original production HTML and JavaScript in
Happy DOM. The Rust page uses Node's source-phase Wasm loader after the
test compares the served binding and Wasm with the build files. Both run
the actual map workers, paint in Skia and connect to real HTTP and SSE.
The test supplies canvas boxes because Happy DOM has no layout engine.

| Original behavior | Rust implementation | Regression check |
| --- | --- | --- |
| HomePage remounts LiveMap at 750 px. BaseMap preserves transforms within a layout. | The canvas host refits on a layout change and preserves pan and zoom on other resizes. | Both map renderers compare the desktop, narrow and restored frames against the original TypeScript renderer in tests/dom/map.mjs. |
| MobileControls keeps its toggle below the scrollable sheet. Its queries remount on a sheet or theme change. | The grid reserves row three for the toggle. The query cache rechecks attributes and statistics without replacing controls. | tests/dom/controls.mjs checks CSS at 320, 375, 749, 750, 1200 and 1536 px. The paired test checks stale and fresh reads. |
| RobotPositionMapStructure chooses a mipmap before rounding its rotation canvas. | Icon retains the fractional source size. | tests/geometry.rs and the 2× mobile frame comparison cover a request just above the eight-pixel tier. |
| BaseMap ignores movement with an unchanged nonce until the next full redraw. | Palette changes rebuild paths and markers from the latest snapshot. | The paired test observes both Go To map events, checks the unchanged light frame and compares the dark frame after movement. |
| The password visibility button suppresses mouse focus transfer. | The shared button handles mousedown and retains focus during the toggle. | The paired test enables the local form, reveals and masks the empty field, then navigates back without saving. |

The paired runs matched the welcome text, badge, dashboard values and button
states, 15 visible drawer entries, five connectivity links, route titles,
and the HTTP method, path, response status and count for each UI request.
The mobile run made 19 requests and desktop made 17. Both received an
external pause through SSE without an extra attributes GET. The simulator's
battery change produced a second idle event. Light and dark map RGBA hashes
matched at 780 × 1440 and 799 × 800 backing pixels.

For a native comparison, run `node tests/simulator.mjs` with a Chrome
executable supporting source-phase imports. Set `CHROME` if needed. This
runner uses CDP pipes, dispatches mouse and touch input, checks command
bodies and stream events, and writes screenshots under `target`. Chrome
and WebKit both aborted before page load in the sandbox. No native screenshots,
compositor hit testing or full-page pixel results were obtained here.

Local verification passed all 88 Rust tests, strict Clippy on native and
wasm32, formatting, strict Rustdoc, the reference and video checks, and
the full DOM runner. The worker and local map tests matched 52 frames
each, with two more on the limited profile. All four simulator scripts
also passed separately on the current app binary. All 83 release files
matched their loopback responses and a repeat build. Node reported module
format and experimental feature warnings. The original React timer tests
reported MUI anchor warnings under Happy DOM. The bootstrap failure
scenario deliberately returned HTTP 401.
