#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# M5 smoke: release compliance, one-click server + health/metrics/logs,
# backup/verify/restore drill/restore, 100-player regression, Agent MCP
# end-to-end and release bundle assembly.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

TMP="$ROOT/target/m5_smoke"
rm -rf "$TMP"
mkdir -p "$TMP"

echo "== release compliance =="
./scripts/check_release.sh

echo "== one-click start + health/metrics/structured logs =="
export MHQS_RUN_DIR="$TMP/run"
export MHQS_ADDR="127.0.0.1:17777"
export MHQS_ADMIN_ADDR="127.0.0.1:17778"
export MHQS_MAX_PLAYERS=100
cargo build -q --release -p mhqs-server
./scripts/start_server.sh > "$TMP/server.out" 2>&1 &
SERVER_PID=$!
cleanup() {
  if [[ -n "${SERVER_PID:-}" ]]; then
    kill "$SERVER_PID" 2>/dev/null || true
    wait "$SERVER_PID" 2>/dev/null || true
  fi
}
trap cleanup EXIT
for _ in $(seq 1 100); do
  if curl -fsS --max-time 1 "http://${MHQS_ADMIN_ADDR}/healthz" >/dev/null 2>&1; then
    break
  fi
  sleep 0.2
done
curl -fsS "http://${MHQS_ADMIN_ADDR}/healthz" > "$TMP/health.json"
cat "$TMP/health.json"
echo
python3 - "$TMP/health.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
assert d["status"] == "ok"
assert d["room_id"] == 1
assert d["max_players"] == 100
assert d["map_id"] == "banquet_hall"
assert d["ugc_enabled"] and d["log_enabled"]
assert d["degraded"] is False
print("healthz: ok")
PY
MHQS_ADMIN_URL="http://${MHQS_ADMIN_ADDR}" ./scripts/healthcheck.sh /metrics > "$TMP/metrics.json"
cat "$TMP/metrics.json"
echo
python3 - "$TMP/metrics.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
assert d["status"] == "ok"
assert d["budgets"]["tick_p95_ms"] == 12.0
assert d["budgets"]["aoi_entity_cap"] == 150
assert d["metrics"]["ticks"] >= 1
print("metrics: ok")
PY
grep -q '"event":"server_start"' "$MHQS_RUN_DIR/logs/server.log"
echo "structured log: ok"
kill "$SERVER_PID" 2>/dev/null || true
wait "$SERVER_PID" 2>/dev/null || true
SERVER_PID=""
trap - EXIT

echo "== backup -> verify -> restore drill -> restore =="
BIN="target/release/mhqs-server"
"$BIN" --ugc-dir "$MHQS_RUN_DIR/data" --backup-now "$MHQS_RUN_DIR/backups" > "$TMP/backup.json"
cat "$TMP/backup.json"
echo
BACKUP_FILE="$(python3 - "$TMP/backup.json" "$MHQS_RUN_DIR/backups" <<'PY'
import json, os, sys
record = json.load(open(sys.argv[1]))
print(os.path.join(sys.argv[2], os.path.basename(record["storage_key"])))
PY
)"
"$BIN" --backup-verify "$BACKUP_FILE" > "$TMP/verify.json"
cat "$TMP/verify.json"
echo
python3 - "$TMP/verify.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
assert d["ok"] is True and d["integrity"] == "ok"
print("backup verify: ok")
PY
"$BIN" --restore-drill "$BACKUP_FILE" > "$TMP/drill.json"
cat "$TMP/drill.json"
echo
python3 - "$TMP/drill.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
assert d["ok"] is True
print("restore drill: ok")
PY
"$BIN" --restore "$BACKUP_FILE" --ugc-dir "$MHQS_RUN_DIR/data" --yes > "$TMP/restore.json"
cat "$TMP/restore.json"
echo
python3 - "$TMP/restore.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
assert d["ok"] is True
print("restore: ok")
PY

echo "== 100-player regression =="
cargo run -q -p mhqs-server --example scale_100 > "$TMP/scale.txt"
tail -n 15 "$TMP/scale.txt"
grep -q "result: PASS" "$TMP/scale.txt"

echo "== Agent MCP end-to-end =="
cargo build -q -p mhqs-mcp
python3 - "$ROOT" <<'PY'
import json, subprocess, sys
root = sys.argv[1]
proc = subprocess.Popen(
    [f"{root}/target/debug/mhqs-mcp", "--root", root],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
    text=True,
)

def request(req_id, method, params):
    msg = {"jsonrpc": "2.0", "id": req_id, "method": method, "params": params}
    proc.stdin.write(json.dumps(msg) + "\n")
    proc.stdin.flush()
    line = proc.stdout.readline()
    assert line, "mcp server closed stdout"
    return json.loads(line)

init = request(1, "initialize", {})
assert init["result"]["serverInfo"]["name"] == "mhqs-mcp"
tools = request(2, "tools/list", {})["result"]["tools"]
names = {tool["name"] for tool in tools}
expected = {
    "scene_run", "screenshot", "assert_entity", "assert_screen_nonblank",
    "replay_hash", "audio_describe", "festival_describe", "room_simulate",
    "ugc_review_flow", "ops_backup_drill",
}
assert expected <= names, f"missing tools: {expected - names}"

def call(req_id, name, arguments=None):
    result = request(req_id, "tools/call", {"name": name, "arguments": arguments or {}})["result"]
    assert result["isError"] is False, result
    return json.loads(result["content"][0]["text"])

festival = call(3, "festival_describe", {"now_ms": 1_798_099_200_000})
assert festival["active"]["festival_id"] == "winter_solstice", festival
sim = call(4, "room_simulate", {"players": 100, "ticks": 30, "map": "banquet_hall"})
assert sim["ok"] and sim["aoi_max_visible"] <= 150 and len(sim["regions"]) == 8, sim
sim_again = call(5, "room_simulate", {"players": 100, "ticks": 30, "map": "banquet_hall"})
assert sim["fingerprint"] == sim_again["fingerprint"], (sim, sim_again)
ugc = call(6, "ugc_review_flow")
assert ugc["passed"] is True, ugc
drill = call(7, "ops_backup_drill")
assert drill["passed"] is True, drill
proc.stdin.close()
proc.wait(timeout=5)
print("agent smoke: PASS", json.dumps({
    "festival": festival["active"]["festival_id"],
    "room_fingerprint": sim["fingerprint"],
    "aoi_max_visible": sim["aoi_max_visible"],
    "ugc_passed": ugc["passed"],
    "backup_passed": drill["passed"],
}, ensure_ascii=False))
PY

echo "== release bundle =="
./scripts/make_release_bundle.sh

echo "M5 SMOKE: PASS"
