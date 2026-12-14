# Robot port

## Selecting families

The default features include all four vendors and the simulator. To package only Viomi, use `cargo build --locked --no-default-features --features viomi`. Combine any of `roborock`, `dreame`, `viomi`, `midea` and `simulator` with commas. The build script filters models and remaps the shared capability catalog for both registration modes. With every feature disabled the registry is empty and the router still accepts custom implementations.

Without `simulator`, construct `Robot(adapter)` with a concrete implementation of `ValetudoRobot`. The `DynRobot` alias and `boxed()` remain available. The mock implementation, map generator, default type parameter, default constructor and random-source constructor require `simulator`.

| JavaScript source | Rust | Checks |
|---|---|---|
| core/ValetudoRobot, core/ValetudoRobotFactory | ValetudoRobot, registry::resolve | every_registration_and_detection_rule, reserve_override_and_invalid_inputs |
| robots/* model declarations and firmware properties | registry::ModelProfile, DeviceInfo, CapabilityProfile | firmware_properties, tools/profiles.cjs --check |
| webserver/RobotRouter, CapabilitiesRouter and capabilityRouters | Robot::request, dispatch and MockValetudoRobot::capability_request | express_capability_routes_and_entities, matches_original_mock, matches_original_commands, error_and_unknown_paths |
| robots/mock, entities/map | mock.rs, map.rs | motion_and_reset, deterministic_wifi, wifi_scan_variants, consumption, docking and voice-pack tests |

The registry stores vendor declarations for all 56 exported implementations in registration order. The extractor replaces transport constructors, injects synthetic device files and calls the original detection handlers for 92 cases. It checks both configuration modes and captures capability properties, presets, wire values and quirk descriptions. Runtime firmware and model selection use file contents supplied by the caller. The registry does not connect to hardware or implement vendor command execution.

The registry exposes the adapter family independently of the displayed brand.
The driver crate owns the session and implements the trait through
`live::LiveRobot`. See [session integration](../drivers/PORTING.md).
Use `Robot::boxed` when the application selects a `Box<DynRobot>` at startup.
Both forms preserve the same request and revision API.

`Robot::request` advances local timers and calls `poll_state` only on GET
of /state and /state/attributes. Map GET and revision checks use the cache.
The simulator's default poll_state uses its local state. Live capabilities
use `dispatch` after checking registration. It constructs Valetudo entities,
translates operations to positional arguments, wraps results and distinguishes
missing routes, bad actions and firmware failures. Tests compare 251 requests
across 52 capability names to the original Express routers. The oracle
records method calls in memory with schema middleware bypassed. Basic control
and the two mop-dock trigger routers use JavaScript property lookup. A
singleton array containing a method name selects it. The other routers
continue to compare action strings strictly. The caller
retains responsibility for request schemas and binary stream routes.

The simulator preserves the original 32 capabilities, including inert zone cleaning, mapping and pending-change callbacks, the mixed mop lifetime units and the unsorted map with duplicate wall corners. Robot timers advance on polling. The Wi-Fi scan returns immediately so a shared HTTP lock never sleeps during a simulated scan. Logger messages go to stderr. The host owns SSE, validation and event persistence. Malformed inputs outside the documented payload shapes may differ from JavaScript coercions.

The original tree had no dedicated mock router suite. The Node fixtures exercise the original Express handlers in memory. The Rust tests compare 58 GET responses and 33 commands plus deterministic Wi-Fi scans. Time and UUID fields are validated independently. SHA-256 covers every compressed pixel. These are local differential tests, separate from any whole-app migration gate.

From this directory, build, lint, tests and reference checks passed. Node checks require the upstream dependencies and backend build metadata. Omitting --check regenerates the checked-in JSON.

```sh
cargo build --locked
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
node tests/reference.cjs --check
node tests/dispatch.cjs --check
node tools/profiles.cjs --check
```
