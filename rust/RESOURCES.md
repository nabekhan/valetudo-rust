# Local simulator resources, December 14, 2026

Apple M1, macOS, Node 24.22.1 versus the packaged Rust executable at rust/app/target/dist/valetudo. Original commit 8f8ec1e. Both processes used non-embedded MockValetudoRobot, temporary configurations and loopback. MQTT, updates, discovery and NTP were disabled. The optional generated OpenAPI schema was absent. No physical device or browser process was measured.

Run from the repository root after packaging.

```sh
python3 rust/checks/resources_macos.py
python3 rust/checks/resources_macos.py --encoding gzip --rounds 3
```

Each trial starts a fresh process. Order alternates across trials. Startup ends at the first successful robot identity response. Idle sampling starts after a one-second settling period. Each request group has three warmups then serial HTTP requests on a persistent connection. CPU counts server user plus system time. RSS is resident memory sampled at each boundary, including shared pages. It is not peak memory. Each table reports medians across trials.

## Uncompressed, five trials

| Metric | Node | Rust |
|---|---:|---:|
| Time to ready (ms) | 371.162 | 33.374 |
| CPU over four idle seconds (ms) | 0.529 | 1.117 |
| Idle RSS (MiB) | 157.703 | 17.609 |
| CPU for 1,500 status reads (ms) | 246.534 | 74.014 |
| Median status latency (ms) | 0.186 | 0.132 |
| Status response (bytes) | 1157.0 | 1157.0 |
| CPU for 30 map reads (ms) | 361.603 | 562.645 |
| Median map latency (ms) | 12.297 | 19.552 |
| 95th percentile map latency (ms) | 14.062 | 20.562 |
| Map response (bytes) | 3636897.0 | 3636897.0 |
| RSS after maps (MiB) | 223.328 | 98.0 |

## Gzip, three trials

| Metric | Node | Rust |
|---|---:|---:|
| Time to ready (ms) | 328.944 | 34.998 |
| CPU over four idle seconds (ms) | 0.601 | 1.169 |
| Idle RSS (MiB) | 157.703 | 17.562 |
| CPU for 1,500 status reads (ms) | 455.095 | 99.455 |
| Median status latency (ms) | 0.248 | 0.15 |
| Status response (bytes) | 269.0 | 270.0 |
| CPU for 30 map reads (ms) | 1844.534 | 1214.224 |
| Median map latency (ms) | 57.388 | 40.673 |
| 95th percentile map latency (ms) | 62.378 | 41.073 |
| Map response (bytes) | 711486.0 | 759087.0 |
| RSS after maps (MiB) | 245.266 | 98.438 |

## Browser assets

The full built frontend directory contains 2,327,662 bytes in the original and 3,651,134 bytes in Rust/Wasm. The HTML, main scripts, styles and Wasm module total about 167 KB and 721 KB respectively after gzip level 6. These estimates exclude lazy chunks, images and fonts. Actual page transfer and client memory depend on browser caching and the screens visited.
