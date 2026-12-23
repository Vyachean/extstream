#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
gjs -m companion/test-client.js
