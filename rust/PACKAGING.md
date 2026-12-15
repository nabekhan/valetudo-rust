# Local Rust distribution

> This review describes the initial loopback port. See [device integration and software parity](DEVICE.md) for the current runtime options and remaining gaps.

The host executable serves the Rust browser and HTTP API on one loopback
origin. The universal build starts a disposable MockValetudoRobot unless explicitly configured.
The original npm build, production entry points and device images are unchanged.

## Vendor packages

The default package includes all four families and the simulator for development.
Each vendor package uses the same browser assets, services and HTTP API.
Cargo compiles only the selected drivers, map decoders and transport.
The robot crate filters the model registry and remaps shared capability indices at build time.
A vendor binary requires an explicit supported configuration through
`VALETUDO_CONFIG_PATH`. It rejects the simulator, other families and missing settings.
The existing loopback restrictions still apply. These are host packages for integration testing.

After setting the build environment below, use one of these commands from the repository root.

```sh
sh rust/app/package.sh roborock
sh rust/app/package.sh dreame
sh rust/app/package.sh viomi
sh rust/app/package.sh midea
```

Use `sh rust/app/package.sh all` to produce all five executables in
`rust/app/target/dist/` and `python3 -B rust/checks/vendor_packages.py` to verify them.
That check needs the original Node dependencies, Python 3 and OpenSSL.
The individual packages have a vendor suffix, so they can coexist with the universal
`valetudo` executable. A bare `sh rust/app/package.sh` builds just the universal package.

For development with loose assets, select features explicitly. Cargo combines
features, so omitting `--no-default-features` keeps every vendor and the simulator.
Select at least one vendor. The simulator can be added to any vendor combination.

```sh
cargo build --manifest-path rust/app/Cargo.toml --release --locked --no-default-features --features roborock
```

## Build and run

Run from the repository root. These are the paths for the existing checkout.
The PATH entry locates the installed wasm-bindgen CLI. The browser has its own
Cargo cache here. Omit those two exports when using a common cache and a CLI
already on PATH.

```sh
export PATH="$PWD/rust/.overnight/tools/bin:$PATH"
export VALETUDO_BROWSER_CARGO_HOME="$PWD/rust/browser/target/cargo"
export CARGO_NET_OFFLINE=true
sh rust/app/package.sh
env -i PATH="" TMPDIR="$PWD/rust/app/target" PORT=8080 "$PWD/rust/app/target/dist/valetudo"
```

Open <http://127.0.0.1:8080/> and stop with Ctrl-C. Use `PORT=0` to
have the OS choose a port and read the URL from stderr. The executable
can be copied by itself to another directory on the same host. Set TMPDIR
to a writable existing directory, or let the OS choose. The working
directory needs no configuration, JavaScript packages or sidecar files.
Plain HTTP on loopback is the intended boundary.

The build here used Rust 1.100.1 on aarch64-apple-darwin, the
`wasm32-unknown-unknown` target, wasm-bindgen-cli 0.2.130, the native
compiler and linker, a POSIX shell, gzip, and the existing
locked npm dependency tree. The build reads artwork, fonts, notices,
configuration and other resources from the checkout. It invokes no npm,
Node, original application build or JavaScript compiler. A fresh Cargo cache
needs the locked dependencies fetched before enabling offline mode. Both
crates retain their own workspace and Cargo.lock.

The wasm-bindgen web loader fetches `./valetudo_bg.wasm`. Use a browser
supporting WebAssembly, ES modules and top-level await. Opening the HTML
from disk bypasses the API and HTTP MIME handling.

### Selecting the original UI

To use an already built original frontend with the same Rust backend,
set the static root explicitly. This also works for an alternate trusted
Rust bundle. Only put public browser files in that directory.

```sh
env -i PATH="" PORT=8080 VALETUDO_ASSETS="$PWD/frontend/build" "$PWD/rust/app/target/dist/valetudo"
```

An empty override or a path without a regular `index.html` fails at startup.
No missing asset falls through to the other browser. Original asset chunks
are excluded from the Rust package. The reference UI still needs its own
original frontend build at the supplied path. The native backend runs
without Node in either mode.

For development, run `sh rust/browser/build.sh` followed by
`cargo run --locked --manifest-path rust/app/Cargo.toml`. An ordinary Cargo
build serves `rust/browser/target/assets` directly and warns if absent.
Without a browser build the API remains available and missing pages return
404. Use the distribution path above for relocation. A later ordinary
Cargo build can replace the binary in `target/release`.

## Source and behavior

| Original source or flow | Local equivalent | Evidence |
|---|---|---|
| Root package build, frontend production build | [package.sh](app/package.sh) runs [build.sh](browser/build.sh) before the host build. Fresh staging excludes obsolete chunks. | [bundle.sh](browser/tests/bundle.sh) regenerates the bindings and compares both outputs, imports and resource references. |
| backend/package.json pkg assets | [build.rs](app/build.rs) with `VALETUDO_EMBED_UI=1` enumerates the generated tree in sorted order and embeds bytes at compile time. | [package.sh verification](checks/package.sh) compares two sets of files and the two host executables. |
| WebServer.js static middleware and final 404 | [browser.rs](app/src/browser.rs) selects the override or extracts once under a private process directory. [http.rs](app/src/http.rs) retains the common auth, routing and ServeDir layers. | [package.py](checks/package.py) starts a relocated executable with empty PATH, verifies the extracted copy, every asset over HTTP, MIME, gzip, ranges, cache validation, error bodies, auth, persistence, SSE and a local MQTT broker lifecycle. |
| ArchMe `open` from UI through robot and capability queries | The generated module starts the Rust shell and renders the dashboard. | [simulator.mjs](browser/tests/dom/simulator.mjs) with `--package` fetches both files over HTTP, checks against the local build, then imports that downloaded pair unmodified from a temporary directory for Node’s module loader. |
| Original HTTP server comparison | [http_diff.py](checks/http_diff.py) gives both servers the original files so response bytes, ETags and mtimes can be compared directly. | The separate package check exercises the embedded UI with no override. |

The original parser runs before version headers. Malformed JSON returns
500 without the version header, while an unknown basic-control action
returns 400 with it. Unsatisfiable static ranges return 500 with
`Content-Range`. Unknown GETs use the original random HTML 404 pages.
Extracted files get fresh mtimes, so validators can change on restart.
Temporary files are removed on orderly shutdown. A forced kill may leave
the private directory behind. The package needs writable temporary storage
for a full copy of the UI plus runtime settings and logs.

## Check the package

With the build environment above, run any of the following from the root.

```sh
python3 -B rust/checks/package.py
sh rust/checks/package.sh
sh rust/checks/verify.sh
```

The first checks the existing executable using Python 3 and the checkout
fixtures. The second builds twice and adds browser tests, native and Wasm
Clippy, generated binding checks and the packaged UI workflow. It needs
Node 24 and the locked development dependencies under `rust/browser/tests/dom`.
The full runner includes those checks, [backend verification](BACKEND.md)
and the original Node test selection. It also needs the original built UI,
the npm dependencies, OpenSSL, cached Rust crates and rust-anything.
Run sequentially to avoid sharing build output between invocations.

For additional comparisons, the existing browser tests can use the host
release as their backend. These runs supply explicit asset directories for
both UIs. Only the packaged simulator test above imports the downloaded pair.

```sh
(
  cd rust/browser
  export VALETUDO_TEST_APP="$PWD/../app/target/dist/valetudo"
  for profile in desktop mobile; do
    node --disallow-code-generation-from-strings --frozen-intrinsics tests/dom/compare.mjs "$profile" || exit 1
    node --disallow-code-generation-from-strings --frozen-intrinsics tests/dom/compare.mjs "$profile" navigation || exit 1
    node --disallow-code-generation-from-strings --frozen-intrinsics tests/dom/compare.mjs "$profile" provision || exit 1
    node --disallow-code-generation-from-strings --frozen-intrinsics tests/dom/compare.mjs "$profile" controls || exit 1
    node --disallow-code-generation-from-strings --frozen-intrinsics tests/dom/compare.mjs "$profile" readonlyWifi || exit 1
  done
  for scenario in setup schedule admin; do
    node "tests/dom/$scenario-simulator.mjs" || exit 1
  done
)
```

### Local evidence on 2026-12-14

- The two package builds matched byte for byte. A third offline build with
  neither node nor npm on PATH produced the same 22,717,536-byte arm64
  Mach-O executable. Its SHA-256 was
  `a7c08e2f958982928aa644b15bc1eb3201d7b49ce3ebc74883c8d9eb317be730`.
  The host loader listed only system libraries. A missing wasm-bindgen
  stopped packaging without replacing the prior executable.
- All 83 HTTP assets matched disk. Regenerating the bindings gave identical
  JS and Wasm with 333 function imports. The downloaded module pair
  booted, rendered the map, drove the simulator, changed device settings
  and enabled authentication. The relocated process passed 33 HTTP writes
  and readbacks, persistence, SSE and MQTT reconnection checks.
- The desktop and mobile comparisons matched 15 drawer routes, 17 desktop
  and 19 mobile API responses, and four light/dark map hashes. Setup,
  scheduling and admin simulator scripts passed. Node reported experimental
  frozen intrinsics and module-type detection warnings in the test harness.

### Shutdown under MQTT load

The first debug broker smoke run during a parallel build exceeded the
four-second process timeout after logging shutdown. Tokio can still be
waiting for a discarded blocking map job. The compressor now checks for
a closed receiver between buffered writes. Five consecutive local broker
checks completed in under one second each after this change. The original
timeout remains in place. The initial timeout's exact cause was not traced.

One round-trip test then observed a missing Homie `init` at shutdown.
A focused peer reproduced the failure by withholding PUBACK for a large
map. The controller now sends the initial transition through the same
bounded shutdown path as the remaining disconnect messages, before
unsubscribing. See [the lifecycle tests](mqtt/src/tests/lifecycle.rs)
and [MQTT integration notes](mqtt/PORTING.md).

## Limits

- The repeated-build check covers unchanged inputs on this host, including
  the checked-out version, optional backend build metadata, egg HTML mtime,
  assets, dependency caches and toolchain. Cross-machine binary identity
  and clean-room builds have not been established.
- This produces a local host binary. Original static Linux ARMv7, low-memory
  and AArch64 targets, signing, release manifests, installers and hardware
  deployment are outside this build. It links host system libraries.
- Happy DOM and Skia exercise the compiled Wasm. Native layout, touch,
  compositing, audio output, authentication prompts and browser-specific
  module support remain unverified. See [browser differences](browser/STATUS.md#differences-and-limits)
  for map and camera limits, Markdown handling and UI differences, and
  [asset credits](browser/THIRD_PARTY.md) for unresolved media attribution.
- [Backend limits](BACKEND.md) still apply. Firmware peers, network setup,
  discovery and time services use loopback or supplied observations. No
  physical device integration, clock adjustment, system service management,
  replacement of running executables or reboot was tested. This checkout
  lacks the generated OpenAPI schema and uses the original fallback HTTP
  validation behavior.

## Static Linux releases

Build the browser with wasm-bindgen 0.2.130, then run the same target jobs as
the local CI workflow. Docker needs a Linux engine and room for the pinned
Rust image and Cargo caches. Nothing is uploaded.

```sh
sh rust/browser/build.sh
sh rust/app/targets.sh all
```

Replace `all` with `armv7`, `armv7-lowmem` or `aarch64` for a single job.
The output under `rust/app/target/cross/dist` includes static musl executables,
matching guards and a native release index for the requested variants.
Use a clean checkout for release builds. Git HEAD and its timestamp supply
version metadata and the bundled HTTP validator timestamp. The container
uses fixed source and build paths. Keep the same toolchain image and browser
bytes for a reproducibility comparison. Debian build dependencies can change
if the image is rebuilt against newer package repositories.

The ARMv7 packages use the hard-float ABI. The low-memory build limits Tokio
to one worker and eight blocking threads and selects the driver's reduced
memory mode. These limits do not impose a V8 heap limit on a native runtime.
Each job checks ELF machine, ABI and linkage and runs the simulator in QEMU
without network access. A separate internal Docker network exercises the
device entry point against synthetic firmware, a broker and a time server.
These checks establish no physical device compatibility.

To repeat the build using a separate cache, run
`VALETUDO_REBUILD=1 sh rust/app/targets.sh all` and compare the two
`valetudo-release.json` files under `rust/app/target/{cross,rebuild}/dist`.
The index includes SHA-256 digests of both executables for each variant.

### Local release assets

After the all-target build, set `VALETUDO_UPX` to the absolute path of a
trusted static ARM Linux UPX tool and run `sh rust/app/release.sh`. The
offline container runs the tool through QEMU. The local comparison used
UPX 3.96. A release build has no dependency on a Valetudo checkout.
Repeat with `VALETUDO_REBUILD=1` after building the second target set.
Run `python3 -B rust/checks/release_compare.py` with VALETUDO_ORIGINAL set
for a test against the pinned workflow and original manifest builder.

For a local nightly inventory, set `VALETUDO_NIGHTLY=1` for both
release builds and the comparison. The version then uses the current
commit. To include change notes, place identical UTF-8 files named
`changelog_nightly.md` in each target distribution directory first.
The manifest helper reports absent binaries individually. Packaging
still requires all six. Neither mode publishes artifacts.

The six upstream service names cover raw and UPX-compressed ARMv7,
low-memory ARMv7 and AArch64 builds. The local build uses UPX level 1
to bound compression time under emulation. The original uses best LZMA
on patched Node binaries. Each compressed service must decompress to
the exact native ELF and boot independently under QEMU. The separate
`valetudo.openapi.schema.json` is the full generated API document.
`valetudo_release_manifest.json` lists the six service hashes and uses
the commit timestamp in UTC for reproducibility. Only use a complete
successful build. Rerun both steps after a source change.

Use the raw service and guard with the native `valetudo-release.json`
index for pinned updates. The upstream-shaped assets support offline
compatibility checks. They do not enable the public Node feed or establish
that a packed service meets a physical robot's memory budget.
