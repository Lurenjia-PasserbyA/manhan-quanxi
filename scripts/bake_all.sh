#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Bake every official asset deterministically and regenerate the manifest.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
SEED="${MHQS_SEED:-42}"
SIZE="${MHQS_TEXTURE_SIZE:-512}"
cargo run -p mhqs-asset-baker --release -- bake-all --root . --seed "$SEED" --size "$SIZE"
