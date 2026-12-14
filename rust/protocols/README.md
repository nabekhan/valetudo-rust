# Valetudo protocol codecs

This crate implements the local packet and map formats below the robot adapters. It has no transport or runtime dependencies on Node. The ArchMe components under `root.server.drivers` remain separate. The caller owns socket I/O, retries, request correlation, clocks, room metadata, device state and publication.

| JavaScript source under backend/lib | Rust entry points |
| --- | --- |
| miio/Codec, Stamp, MiioHeader | `miio::Codec::{new,encode,decode}`, `miio::Stamp::at`, `miio::hello` |
| msmart/MSmartPacket, MSmartProvisioningPacket, BEightParser | `msmart::Packet::{decode,encode,parse}`, `msmart::Provisioning::{decode,encode}` |
| robots/roborock/RoborockMapParser | `maps::roborock::parse` takes raw RR or gzip |
| robots/3irobotix/ThreeIRobotixMapParser | `maps::threeirobotix::parse` takes zlib, `parse_raw` takes inflated bytes |
| robots/dreame/DreameMapParser | `maps::dreame::parse` takes raw I-frames or base64 zlib, including embedded saved maps |
| robots/midea/MideaMapParser | `maps::midea::Map::default()`, then `update(kind, &data)` and `current()` |

Supply one MiIO codec per device. Decode can replace the synthetic or previous token on a header-only handshake. Encode takes an explicit device ID and timestamp in seconds. The borrowed MSmart payload lasts as long as its input buffer. B8 parsing returns JSON with the DTO fields, the string `SKIP` or null. Callers needing DTO class identity must retain the message type and command.

Map outputs are Valetudo v2 JSON. A publisher must supply a fresh `metaData.nonce`. Set Midea's `rooms` object before applying an image and `docked` before taking a snapshot. The other parsers return JSON null for recognized cases without a usable map. Extract individual entries from an external Dreame multi-map envelope before parsing.

## Checks

Run from this directory with Node, the original backend dependencies and generated Midea protobuf code available. Cargo invokes the original parsers in tests only.

```sh
cargo fmt --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

The Rust tests read 32 upstream map cases and two extra Dreame samples including the frame in the multi-map envelope. Each comparison checks the entire JSON value including layer order, pixel runs and entities. Midea has 13 synthetic incremental updates and one docked snapshot. Packet comparisons include 23 B8 messages and five MiIO datagrams recorded with a fixed clock and synthetic token. Other tests exercise MSmart and provisioning frames, invalid sizes, checksums, stamp expiry and handshake changes.

The live comparison in [map_oracle.cjs](tests/map_oracle.cjs) processes 34 original binary samples and 39 damaged or incomplete variants, including shortened headers, checksums and interrupted compression streams. It compares the parse result or rejection and strips only random map nonces. A second sequence checks each snapshot and failure outcome after 31 Midea updates. This covers firmware flag fields after coordinates, rectangular image boundaries, and the different points where malformed track, carpet, zone and semantic data clear previous entities.

For 3irobotix, `parse_raw` reports `Error::MissingImage` when flags announce an image without an image marker. The compressed upload entry point ignores that frame, as in the JS parser. A header shorter than four uncompressed bytes yields null. Keep the last published map on ignored frames or errors.

The optional comparison below requires the original backend dependencies and generated Midea protobuf JavaScript. It reads only the local sources and fixtures.

```sh
for name in b8 miio dreame midea; do
    node "tests/$name.cjs" | cmp - "tests/$name.json" || exit 1
done
node --test ../../backend/test/lib/msmart/*_test.js ../../backend/test/lib/robots/*/*MapParser_test.js
```

## Limits

* Decoding rejects malformed lengths, invalid checksums and encrypted JSON errors explicitly. The original MiIO codec sometimes logged an error and returned an empty message. JSON number formatting and integer-like key ordering can differ from JavaScript, affecting exact outgoing bytes.
* Inflated maps are limited to 16 MiB. Nested saved-map merging is limited to one level. 3irobotix integer coordinates assume an even map width in centimetres. Midea semantic parsing consumes only the protobuf fields needed to emit obstacles.
* These tests cover local formats. They do not exercise hardware, network sessions, dummy clouds, retries, or model-specific command routing. No rust-anything bridge or gate was generated for these class-based units. The differential tests do not establish an application cutover.
