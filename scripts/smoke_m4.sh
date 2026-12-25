#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# M4 smoke: server probe, UGC/festival/zone/ambient/collection/quality demo,
# 100-player scale run, and wasm demo build.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

echo "== server probe (m4-scale) =="
cargo run -q -p mhqs-server -- --check --root .

echo "== M4 feature demo (UGC gate / festival / zones / ambient / collection / quality / delta) =="
cargo run -q -p mhqs-server --example m4_demo

echo "== 100-player scale example (tick / snapshot / AOI / bandwidth budgets) =="
cargo run -q -p mhqs-server --example scale_100

echo "== wasm demo build =="
scripts/build_web.sh
