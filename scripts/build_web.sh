#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Build the wasm demo and copy it into docs/ for GitHub Pages.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

rustup target list --installed | grep -q wasm32-unknown-unknown || {
  echo "installing wasm32-unknown-unknown target..."
  rustup target add wasm32-unknown-unknown
}

cargo build -p mhqs-web --release --target wasm32-unknown-unknown

WASM="target/wasm32-unknown-unknown/release/mhqs_web.wasm"
mkdir -p docs
cp "$WASM" docs/mhqs_web.wasm
cp web/index.html docs/index.html
cp web/app.js docs/app.js
# Also mirror as a standalone folder for local previews without docs/*.md.
mkdir -p web/dist
cp "$WASM" web/dist/mhqs_web.wasm
cp web/index.html web/dist/index.html
cp web/app.js web/dist/app.js

echo "wasm demo built:"
ls -la docs/mhqs_web.wasm docs/index.html docs/app.js
