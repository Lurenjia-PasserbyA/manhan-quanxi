#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# M3 smoke: server probe + 8-client authoritative room demo (sync, view/skin/
# theme broadcast, interaction adjudication, banquet atmosphere, reconnect).
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
echo "== server probe =="
cargo run -q -p mhqs-server -- --check --root .
echo "== 8-client room demo =="
cargo run -q -p mhqs-server --example room_demo -- --root .
