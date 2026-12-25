#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Run the full cooking loop headlessly and capture screenshots for all three
# camera views. Uses the software Vulkan driver when present.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
if [[ -f /usr/share/vulkan/icd.d/lvp_icd.json ]]; then
  export VK_ICD_FILENAMES="${VK_ICD_FILENAMES:-/usr/share/vulkan/icd.d/lvp_icd.json}"
fi
SCRIPT=$(cat <<'CMDS'
select cabbage
move_to -4.9 -4.4
interact
select chicken
interact
move_to -3.6 -1.5
interact
wait 2.0
set_view top_down
orbit 30
zoom 0.9
screenshot .screenshots/m1_top_down.png
set_view first_person
screenshot .screenshots/m1_first_person.png
set_view third_person
move_to 0.0 -3.3
interact
wait 2.5
move_to 3.3 -0.2
interact
move_to 0.0 5.4
interact
screenshot .screenshots/m1_third_person.png
move_to 0.0 5.7
interact
interact
wait 0.2
state
CMDS
)
cargo run -p mhqs-client -- --headless --root . --script "$SCRIPT" --color never
