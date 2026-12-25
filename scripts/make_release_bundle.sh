#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Build the release binaries and assemble a redistributable bundle with all
# license notices, official manifest, maps/configs and the wasm demo.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

VERSION="$(grep -m1 '^version = ' Cargo.toml | sed -E 's/version = "([^"]+)"/\1/')"
ARCH="$(uname -m | sed 's/x86_64/x86_64/; s/aarch64/aarch64/')"
NAME="manhan-quanxi-${VERSION}-linux-${ARCH}"
OUT_ROOT="target/release-bundle"
STAGE="${OUT_ROOT}/${NAME}"

cargo build --release -p mhqs-server -p mhqs-client -p mhqs-mcp -p mhqs-asset-baker

rm -rf "$STAGE"
mkdir -p "$STAGE/bin" "$STAGE/licenses" "$STAGE/docs" "$STAGE/assets/official" "$STAGE/configs" "$STAGE/maps"

for bin in mhqs-server mhqs-client mhqs-mcp mhqs-asset-baker; do
  cp "target/release/${bin}" "$STAGE/bin/${bin}"
done
cp LICENSE NOTICE THIRD_PARTY_NOTICES ASSETS_LICENSE.md README.md AGENT_INTERFACE.md "$STAGE/"
cp assets/official/ui/OFL.txt "$STAGE/licenses/NotoSansSC-OFL.txt"
cp assets/manifests/official_assets.json "$STAGE/assets/official/"
cp configs/*.json configs/*.toml "$STAGE/configs/"
cp maps/*.json "$STAGE/maps/"
cp docs/index.html docs/app.js docs/mhqs_web.wasm \
   docs/ARCHITECTURE.md docs/M4_REPORT.md docs/M5_REPORT.md "$STAGE/docs/"

TARBALL="${OUT_ROOT}/${NAME}.tar.gz"
tar -czf "$TARBALL" -C "$OUT_ROOT" "$NAME"
( cd "$OUT_ROOT" && sha256sum "${NAME}.tar.gz" > "${NAME}.tar.gz.sha256" )

echo "release bundle: $TARBALL"
echo "sha256: $(cut -d' ' -f1 "${TARBALL}.sha256")"
echo "size: $(du -h "$TARBALL" | cut -f1)"
tar -tzf "$TARBALL" | sed -n '1,20p'
