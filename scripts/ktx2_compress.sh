#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Re-encode the procedural PBR textures to KTX2. Default: Zstd on, quality
# balanced (level 3). Extra args are passed through, e.g.
# `--zstd off`, `--quality fast|balanced|max`, `--zstd-level N`, `--out DIR`.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
SEED="${MHQS_SEED:-42}"
SIZE="${MHQS_TEXTURE_SIZE:-512}"
cargo run -p mhqs-asset-baker --release -- compress-ktx2 --root . --seed "$SEED" --size "$SIZE" "$@"
