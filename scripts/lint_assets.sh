#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Lint official asset manifest, KTX2/WAV/font files, maps and configs.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
cargo run -p mhqs-asset-baker --release -- lint --root . "$@"
