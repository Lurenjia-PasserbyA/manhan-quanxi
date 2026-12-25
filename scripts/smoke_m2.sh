#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# M2 smoke: asset/map lint, cooking with SQLite recipe persistence across
# restarts, screenshot with grouped descriptive labels, and KTX2 compression
# switching demo. Uses the software Vulkan driver when present.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
if [[ -f /usr/share/vulkan/icd.d/lvp_icd.json ]]; then
  export VK_ICD_FILENAMES="${VK_ICD_FILENAMES:-/usr/share/vulkan/icd.d/lvp_icd.json}"
fi
mkdir -p target/m2_smoke .screenshots
DB="target/m2_smoke/recipes.sqlite"
rm -f "$DB" "$DB-wal" "$DB-shm"

echo "== lint / list / map-info =="
cargo run -q -p mhqs-asset-baker -- lint --root .
cargo run -q -p mhqs-asset-baker -- list --root . --kind map
cargo run -q -p mhqs-asset-baker -- map-info --root .

echo "== session 1: cook and persist recipe =="
SCRIPT=$(cat <<'CMDS'
select cabbage
move_to -4.9 -4.4
interact
select chicken
interact
move_to -3.6 -1.5
interact
wait 2.0
move_to 0.0 -3.3
interact
wait 2.5
move_to 3.3 -0.2
interact
move_to 0.0 5.4
interact
screenshot .screenshots/m2_recipe.png
state
CMDS
)
cargo run -q -p mhqs-client -- --headless --root . --db "$DB" --script "$SCRIPT" --color never

echo "== session 2: restart and read saved recipes =="
cargo run -q -p mhqs-client -- --headless --root . --db "$DB" --script "recipes" --json --color never

echo "== KTX2 compression switch (128px demo) =="
rm -rf target/m2_smoke/ktx2_raw target/m2_smoke/ktx2_zstd
cargo run -q -p mhqs-asset-baker -- compress-ktx2 --root . --seed 42 --size 128 \
  --out target/m2_smoke/ktx2_raw --zstd off >/dev/null
cargo run -q -p mhqs-asset-baker -- compress-ktx2 --root . --seed 42 --size 128 \
  --out target/m2_smoke/ktx2_zstd --quality max >/dev/null
du -sh target/m2_smoke/ktx2_raw target/m2_smoke/ktx2_zstd
