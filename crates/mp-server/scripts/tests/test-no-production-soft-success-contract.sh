#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && pwd)"

if rg -n 'SoftSuccess|soft-success|MiscSoftSuccessHandler|MessagesSoftSuccessHandler' \
  "${REPO_ROOT}/backend/src" -g '*.rs'; then
  echo "production SoftSuccess implementation remains" >&2
  exit 1
fi

echo "production SoftSuccess implementation scan is empty"
