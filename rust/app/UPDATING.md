# Native updates

Installation is opt-in on embedded Linux. With a persistent `VALETUDO_CONFIG_PATH`, a `VALETUDO_DEVICE_PATH` and the updater enabled, set `VALETUDO_RUST_UPDATE` to the absolute path of a local JSON file. The server reads it once at startup. The simulator ignores this variable. Restart the service to select a new release.

| Field | Required value |
| --- | --- |
| `target` | Absolute path of the running ELF executable |
| `source` | Absolute local file path or direct HTTPS URL of the raw native binary |
| `sha256` | 64 hexadecimal characters from a trusted, independently verified release |
| `version` | Candidate's exact Cargo package version |

Use an administrator-controlled directory for each of the descriptor and target. Both must be regular files without group or world write access. Symlinks and set-ID targets are refused. The updater must own the target and have write access to its directory. Keep the descriptor out of the browser bundle. Anyone who can replace the descriptor can choose code for execution at the next restart.

The SHA-256 pin is the trust anchor. Verify the candidate's provenance, model features and compatibility before configuring the digest. This does not verify a publisher signature. Use an uncompressed Rust build from this port with the matching ELF class, byte order, executable type and machine. The updater checks the `Valetudo-Rust-Release` version marker. It does not install Node packages or select upstream GitHub builds. Packaged or UPX-compressed binaries can hide this marker.

## Installation and recovery

1. Configure a supervisor that restarts the process on clean exit. Make a separate backup of configuration and other persistent data.
2. With the robot docked, send the normal `check`, `download` and `apply` actions to `PUT /api/v2/updater`, waiting for each transition at `GET /api/v2/updater/state`. The local pin takes precedence over the provider selection. The approval timestamp is the local check time. The source URL stays private.
3. Downloads accept up to 128 MiB within 120 seconds. HTTPS uses public root certificates and rejects redirects. Reserve space for both a staging file and a replacement in the target directory. Confirmation expires after ten minutes.
4. Apply checks docking again, rehashes the staged bytes while copying them beside the target and verifies the native format. A durable hard link named `<target>.previous` preserves the old executable before atomic replacement. The filesystem must support hard links and directory sync. Successful installation exits the process so the supervisor starts the new executable.
5. Confirm that the new service is healthy before retiring the recovery link. An existing recovery link blocks another replacement. If startup fails, stop the supervisor, disable the pin and restore the previous executable by renaming `<target>.previous` over the target in the same directory. If interrupted before replacement, both names can refer to the same original inode. Verify the files before removing any link. There is no automated boot-health rollback.

The HTTP integration test uses non-runnable temporary ELF samples. The transport test uses local TLS with a generated test certificate. Neither test executes downloaded data or validates a physical robot.
