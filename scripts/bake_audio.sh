#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Bake the five procedural WAV effects + sfx_seeds.json into assets/official/audio.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
SEED="${MHQS_SEED:-42}"
cargo run -p mhqs-asset-baker --release -- bake-audio --root . --seed "$SEED" "$@"
