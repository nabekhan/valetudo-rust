# Device integration and software parity

The default executable starts the simulator on loopback. Device integrations are opt-in. The original implementation is the reference for API behavior, commands, state transitions and error handling. A matching software trace only establishes the behavior covered by that trace.

## Running an embedded profile

Supply a persistent settings file with `VALETUDO_CONFIG_PATH`, `embedded` set to true, and the [vendor transport settings](app/PORTING.md). Supply a separate JSON file through `VALETUDO_DEVICE_PATH`. Both files must be outside the browser asset tree. If the settings file is absent, the device entry point creates it with the original embedded defaults and automatic selection. New parent directories are created with private permissions. Valid upgrades persist migrated settings. Invalid settings fail startup without replacing the file. This preserves credentials where upstream would restore unauthenticated defaults.

Explicit Linux firmware mode (`linuxDeviceInfo`) selects the lowest assigned private IPv4 address at boot for the HTTP API in addition to loopback. It permits a configured remote MQTT broker and uses network NTP for the scheduling clock. Configure authentication before exposing the service. Use `VALETUDO_BIND_ADDRESS=off`, `VALETUDO_ALLOW_REMOTE_MQTT=0` and `VALETUDO_NTP_MODE=off` to disable those defaults. Snapshots and local development keep loopback and offline defaults. A single private address avoids exposing the API on public interfaces. Multiple interfaces, changing addresses and privileged clock adjustments need explicit operator configuration. Use a private directory for settings and restrict access to credentials.

For a disposable profile, use the [embedded startup check](checks/device_smoke.py). Its synthetic device files allow automatic model selection and firmware version lookup. It exercises the executable with a temporary configuration and a local MiIO responder. It does not need the original repository.

Linux can use the following device file with a configured vendor transport.

```json
{"linuxDeviceInfo":true,"linuxWifi":true}
```

* `VALETUDO_TRANSPORT_PATH` optionally names a separate JSON file with the same fields as `robot.implementationSpecificConfig`. Set that object to `{}` in the application configuration. Use a regular file outside browser assets with mode 0600 and owner root or the service account. The service reopens it on each generation. This keeps credentials out of persisted application settings. Fixtures cannot enable it.
* `linuxDeviceInfo` reads the model and version from the [supported paths](app/src/device/linux_info.rs). Detection discards raw device configuration contents. On embedded profiles it also imports missing transport settings from the selected firmware at startup. MiIO refreshes the local token on retry. Midea loads its local CA. Inline values take precedence and a private transport document replaces automatic import entirely. Imported values stay out of the saved settings.
* `linuxWifi` obtains status and scan data via `iw` and `ip`. It excludes synthetic link, scan and address fields. Network configuration uses the vendor transport. Midea defaults to its local provisioning service at 127.0.0.1 port 9999 in this mode. MiIO sends its router configuration command. A successful command response cannot establish that the new network became reachable.
* `linuxObstacleImages` allows Dreame and Midea to stream regular files approved by the current map and driver. The reader rejects symbolic links, hard links and traversal. Omit the snapshot `images` field.
* `linuxRooms` uses the existing Midea document at `/oem/slam/room_cfg02.settings`. Room edits replace it atomically, retaining permissions and unrelated fields. The reader accepts documents up to 4 MiB. Omit the corresponding snapshot.
* `linuxSpeaker` enables the Midea speaker test using `mp3aplay /oem/sound/2.mp3` with a 15-second timeout. The player gets a fixed environment. With `linuxDeviceInfo`, Midea also checks for the J15 model file and Viomi reads the carpet setting.
* `VALETUDO_SERVICE_FIXTURE` selects the isolated test runtime. It rejects all Linux flags. Omit that variable for device mode.

## Optional services

| Variable | Behavior when enabled |
| --- | --- |
| `VALETUDO_OPENAPI=1` | Enables the generated Valetudo request schemas and returns the active model’s filtered API document at `/swagger/openapi.json`. Also serves Swagger UI at `/swagger/`. Packaged builds enable both by default. Set the variable to 0 to disable them. Development builds opt in. |
| `VALETUDO_BIND_ADDRESS` | Binds an additional HTTP listener on a specific interface address, using the loopback service's port. Vendor callbacks stay on loopback. An embedded IPv4 listener uses multicast mDNS and SSDP when network advertising is enabled. Select a trusted LAN interface and configure authentication before binding. |
| `VALETUDO_ALLOW_REMOTE_MQTT=1` | Allows the configured broker hostname or address. TLS uses normal trust roots or the supplied CA. Certificate exceptions remain limited to literal loopback IPs. |
| `VALETUDO_NTP_MODE=network` | On an embedded profile with NTP enabled, resolves the configured server and applies replies to the scheduling clock. This is the default in Linux firmware mode. |
| `VALETUDO_NTP_MODE=system` | Also sets the Unix clock. Requires clock-setting privileges and a trusted time source. Avoid enabling it on a development host. |
| `VALETUDO_PROCESS_LIMITS=1` | In Linux device mode, raises the process OOM adjustment to at least 666 and requests nice level 10 before creating worker threads. This makes the service more likely to be killed under memory pressure. |
| `VALETUDO_GATEWAY_PING=1` | On embedded Linux, selects the lowest-metric active default route from /proc/net/route and issues a bounded ping every 15 minutes. |
| `VALETUDO_RUST_UPDATE` | Selects a [pinned native release](app/UPDATING.md). The update workflow checks a local file or direct HTTPS source, verifies the digest, preserves a recovery link and exits after installation. |
| `VALETUDO_RECOVERY_DIR` | Enables supervised memory recovery. Use a dedicated, existing private directory with mode 0700 outside the asset tree, unique to this device configuration. |

For supervised recovery, configure a process manager that restarts on clean exit and rate-limits repeated failures. A memory threshold or approved installation triggers a checkpoint. The service saves map and event files, then publishes the cycle marker. On the next startup it consumes the marker and restores the saved state. Each input has an 8 MiB read limit. Abrupt termination does not create a fresh checkpoint. Use the packaged guard under the supervisor to recover a failed update automatically.

## Verification

```sh
sh rust/checks/standalone.sh
sh rust/app/package.sh
python3 -B rust/checks/package.py
python3 -B rust/checks/device_smoke.py
```

For an optional differential run, build the original application's frontend and install its npm dependencies in its own checkout. Run `sh rust/checks/compare-upstream.sh /path/to/Valetudo` from the Rust repository. The harness stages both programs in a temporary directory and compares them on loopback. It compares the bundled HTML bytes before synchronizing the temporary copy's file timestamp for HTTP validators. The standalone executable and normal Rust tests never need that checkout.

To run extended comparisons, set `VALETUDO_ORIGINAL` to the JavaScript repository root. Install Rust Anything and the browser test tools for these checks.

```sh
sh rust/checks/references.sh "$VALETUDO_ORIGINAL"
sh rust/checks/openapi.sh "$VALETUDO_ORIGINAL"
sh rust/app/package.sh all
python3 -B rust/checks/vendor_packages.py
python3 -B rust/checks/browser_vendor.py --package
VALETUDO_EXTENDED_DIFF=1 sh rust/checks/compare-upstream.sh "$VALETUDO_ORIGINAL"
(cd rust/browser && VALETUDO_TEST_APP="$PWD/../app/target/dist/valetudo" node tests/simulator.mjs)
```

For WebKit, follow the [browser test instructions](browser/STATUS.md#reproduction).

The rejection replay uses a common commit identifier in the temporary copy of the original build metadata. It compares version, response headers, bodies and status codes. The Chrome and WebKit comparisons run both interfaces against separate instances of the same Rust backend. HTTP comparisons exercise both backends independently.

## Remaining differences

* Firmware import requires Linux device mode. Missing or malformed keys fail closed. No distribution image is included.
* Production updates use an administrator-pinned Rust build or an operator-verified local native release index. The original public Node release feed cannot safely select compatible native binaries. Automatic boot recovery requires the packaged guard. Direct launch retains manual recovery.
* Browser engines beyond Chrome and Playwright WebKit, multiple network interfaces, external service interoperability and every firmware revision are outside the current comparison. Log views request a 256 KiB tail plus one byte and retry without a range when a short or rotated file cannot satisfy the suffix range.
* The HTTP comparison uses the original checkout's fallback validation. The separate generated-schema comparison covers all 63 request bodies. Auth rejects malformed UTF-8. Timing, queue saturation, clock transitions and invalid inputs can still expose differences.

## Software comparison results

The December 14, 2026 run used the JavaScript checkout at `8d38e5f5` and an Apple Silicon host. The standalone suite passed 398 tests across seven Cargo projects. The application accounts for 105 of those tests, including the guard. Strict Clippy passed for all four single-vendor profiles and the universal profile.

| Boundary | Evidence from this run |
| --- | --- |
| HTTP | 399 comparisons, 18 media and rate-limit checks and 46 additional request replays. The generated schema matched the JavaScript validator on 666 inputs across 63 operations and twelve live HTTP cases. The tests include static validators, combined ranges, authentication, compressed streams and restart. |
| Timers | 46 API and state comparisons, eight imported job traces and seven diagnostic checks. |
| Maps | Roborock S7, Dreame D9 and Viomi V8 upload, damage recovery, room and restriction comparisons. Midea coverage uses recorded frames and the synthetic J12 peer. |
| MQTT | Local DNS and verified TLS, subscription changes, Home Assistant discovery payloads, commands, counters, reconnect and map publication. |
| Camera | Four helper scenarios matched Node, including early exit and an unresponsive process. Four more Rust scenarios covered silence, shutdown, bind failure and spawn failure. A separate test verifies a persistent disable marker. |
| Device and services | Embedded process launch with supplied observations, fake Linux command output and temporary model files, NTP packets, discovery response routing, supervisor checkpoint restoration and temporary ELF replacement. Five guard tests cover HTTP confirmation, failed launch, timeout, interrupted installation and backup tampering. No host clock, wireless settings or installed application changed. |
| Vendor packages | Roborock contained 15 models, Dreame 31, Viomi 3 and Midea 6. The universal build included all 55 and the simulator. Each vendor package rejected out-of-family configurations. |
| Vendor browser sessions | Loopback peers exercised Roborock S7 dashboard commands and S8 video playback, resize and stream shutdown through the packaged Wasm UI. |
| Browser and packaging | 83 packaged files, 33 simulator writes with readback, navigation, live logs and a failed refresh followed by reopening the view. Chrome and WebKit matched desktop and mobile canvas sizes, navigation and commands. Skia matched 52 worker frames. |

These checks overlap. No percentage of total production parity can be inferred from the counts.
