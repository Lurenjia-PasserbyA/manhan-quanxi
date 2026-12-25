#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Synthesise the 4 procedural PBR sets (stove/wood/brick/metal) as KTX2 files.
# Extra args are passed through, e.g. `--zstd off` or `--quality fast|balanced|max`.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
SEED="${MHQS_SEED:-42}"
SIZE="${MHQS_TEXTURE_SIZE:-512}"
cargo run -p mhqs-asset-baker --release -- gen-textures --root . --seed "$SEED" --size "$SIZE" "$@"
