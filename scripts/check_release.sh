#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Open-source release compliance check (M5): required files, SPDX headers,
# secret scan, asset manifest/lint and built web demo artifacts.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

required_files=(
  LICENSE
  NOTICE
  THIRD_PARTY_NOTICES
  ASSETS_LICENSE.md
  README.md
  CONTRIBUTING.md
  CODE_OF_CONDUCT.md
  SECURITY.md
  AGENT_INTERFACE.md
  ASSET_PIPELINE.md
  Cargo.lock
  rust-toolchain.toml
  assets/official/ui/OFL.txt
  assets/manifests/official_assets.json
  docs/ARCHITECTURE.md
  docs/M4_REPORT.md
  docs/M5_REPORT.md
  docs/index.html
  docs/app.js
  docs/mhqs_web.wasm
  scripts/build_web.sh
  scripts/start_server.sh
  scripts/healthcheck.sh
  scripts/smoke_m5.sh
)
missing=0
for file in "${required_files[@]}"; do
  if [[ ! -s "$file" ]]; then
    echo "release-check: missing or empty file: $file" >&2
    missing=1
  fi
done

spdx_missing=0
while IFS= read -r file; do
  if ! head -n 2 "$file" | grep -q "SPDX-License-Identifier: Apache-2.0"; then
    echo "release-check: missing SPDX header: $file" >&2
    spdx_missing=1
  fi
done < <(find crates tools -name '*.rs' -not -path '*/target/*' | sort)

if grep -rEn 'ghp_[A-Za-z0-9]{20,}|AKIA[0-9A-Z]{16}|-----BEGIN (RSA |EC |OPENSSH )?PRIVATE KEY-----' \
  --exclude-dir=target --exclude-dir=.git --exclude-dir=.screenshots . >/dev/null 2>&1; then
  echo "release-check: potential secret/private key found in repository" >&2
  grep -rEn 'ghp_[A-Za-z0-9]{20,}|AKIA[0-9A-Z]{16}|-----BEGIN (RSA |EC |OPENSSH )?PRIVATE KEY-----' \
    --exclude-dir=target --exclude-dir=.git --exclude-dir=.screenshots . >&2 || true
  exit 1
fi

if ! grep -q "Apache License" LICENSE; then
  echo "release-check: LICENSE does not contain the Apache License text" >&2
  exit 1
fi

cargo run -q --release -p mhqs-asset-baker -- verify --root .
cargo run -q --release -p mhqs-asset-baker -- lint --root .

if [[ "$missing" -ne 0 || "$spdx_missing" -ne 0 ]]; then
  echo "release-check: failed" >&2
  exit 1
fi
echo "release-check: ok (files, SPDX headers, secret scan, assets, web demo)"
