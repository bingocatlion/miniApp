#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
runner="${script_dir}/../updates-postgres-external-push-retry-worker-docker-test.sh"

test -x "${runner}"
grep -F 'UPDATES_POSTGRES_URL=' "${runner}" >/dev/null
grep -F -- '--features diesel-backend' "${runner}" >/dev/null
grep -F -- '--test updates_postgres_runtime_test' "${runner}" >/dev/null
grep -F -- 'postgres_external_push_retry_worker_persists_success_after_backend_reopen' "${runner}" >/dev/null
grep -F -- '--ignored --exact' "${runner}" >/dev/null
