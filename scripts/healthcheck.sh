#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Poll the server admin endpoint; exit non-zero unless status == "ok".
set -euo pipefail
BASE_URL="${MHQS_ADMIN_URL:-http://127.0.0.1:7778}"
PATH_SUFFIX="${1:-/healthz}"
body="$(curl -fsS --max-time 3 "${BASE_URL}${PATH_SUFFIX}")"
printf '%s\n' "$body"
printf '%s' "$body" | python3 -c '
import json, sys
data = json.load(sys.stdin)
ok = data.get("status") == "ok"
if not ok:
    print("healthcheck: status is not ok", file=sys.stderr)
sys.exit(0 if ok else 1)
'
