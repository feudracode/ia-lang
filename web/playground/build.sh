#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
cargo build --profile playground --target wasm32-unknown-unknown -p ia-playground-wasm
cp target/wasm32-unknown-unknown/playground/ia_playground_wasm.wasm web/playground/ia_playground_wasm.wasm
ls -lh web/playground/ia_playground_wasm.wasm
