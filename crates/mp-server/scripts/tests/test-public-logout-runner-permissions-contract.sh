#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && pwd)"

for runner in \
  auth-session-public-logout-postgres-outbox-503-red-docker-test.sh; do
  test -x "${REPO_ROOT}/backend/scripts/${runner}"
done

for runner in \
  auth-session-public-logout-postgres-outbox-503-red-docker-test.sh; do
  runner_path="${REPO_ROOT}/backend/scripts/${runner}"
  grep -F '1 passed; 0 failed' "${runner_path}" >/dev/null
  ! grep -F 'expected future-failure RED' "${runner_path}" >/dev/null
  grep -F "! grep -F 'left: 501'" "${runner_path}" >/dev/null
  grep -F "! grep -F 'right: 503'" "${runner_path}" >/dev/null
done

echo "public Logout required runners enforce green failure semantics"
