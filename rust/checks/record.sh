#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
node rust/checks/cases.cjs
rust-anything app record . --http --port 39160 --no-traps --normalize key-order --normalize timestamps --normalize uuids --inputs rust/checks/requests.jsonl --ready 'GET /api/v2/robot' -- node rust/checks/original.cjs
rust-anything app replay .
