#!/bin/sh
# Builds editor.js and its licence list from the exact versions in
# package-lock.json, then tests the browser cleaner.
set -eu
cd "$(dirname "$0")"
npm ci --no-audit --no-fund
npm run build
npm test
