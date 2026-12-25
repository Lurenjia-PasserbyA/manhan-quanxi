#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# One-command authoritative server startup with UGC storage, structured logs,
# admin health/metrics endpoint and backup directory.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

RUN_DIR="${MHQS_RUN_DIR:-target/run}"
ADDR="${MHQS_ADDR:-127.0.0.1:7777}"
ADMIN_ADDR="${MHQS_ADMIN_ADDR:-127.0.0.1:7778}"
MAX_PLAYERS="${MHQS_MAX_PLAYERS:-100}"
MAP="${MHQS_MAP:-maps/banquet_hall.json}"

mkdir -p "$RUN_DIR/data" "$RUN_DIR/logs" "$RUN_DIR/backups"

if [[ "${MHQS_SKIP_BUILD:-0}" != "1" ]]; then
  cargo build --release -p mhqs-server
fi

echo "starting mhqs-server: game=$ADDR admin=$ADMIN_ADDR max_players=$MAX_PLAYERS map=$MAP"
echo "data=$RUN_DIR/data logs=$RUN_DIR/logs backups=$RUN_DIR/backups"
exec target/release/mhqs-server \
  --root . \
  --map "$MAP" \
  --addr "$ADDR" \
  --admin-addr "$ADMIN_ADDR" \
  --max-players "$MAX_PLAYERS" \
  --ugc-dir "$RUN_DIR/data" \
  --log-dir "$RUN_DIR/logs" \
  "$@"
