#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
runner="${script_dir}/../authorization-policy-postgres-process-restart-docker-test.sh"

test -x "${runner}"
grep -F 'TASK_TMP_DIR="${TASK_TMP_DIR:-/Volumes/CodeMain/tmp}"' "${runner}"
grep -F 'mktemp -d "${TASK_TMP_DIR}/uakweb-authorization-policy-postgres-process-restart.XXXXXX"' "${runner}"
grep -F 'AUTHORIZATION_POLICY_POSTGRES_PROCESS_PHASE=create' "${runner}"
grep -F 'docker stop "${NATS_CONTAINER}"' "${runner}"
grep -F 'AUTHORIZATION_POLICY_POSTGRES_PROCESS_PHASE=fail_publish' "${runner}"
grep -F 'docker start "${NATS_CONTAINER}"' "${runner}"
grep -F 'curl -fsS "http://127.0.0.1:${NATS_MONITOR_PORT}/jsz" >/dev/null' "${runner}"
grep -F 'AUTHORIZATION_POLICY_POSTGRES_PROCESS_PHASE=recover' "${runner}"
! grep -F 'AUTHORIZATION_POLICY_POSTGRES_PROCESS_PHASE=claim' "${runner}"
grep -F -- '--bin authorization_policy_postgres_process_contract' "${runner}"
grep -F 'docker rm -f "${POSTGRES_CONTAINER}" "${NATS_CONTAINER}"' "${runner}"
grep -F 'rm -rf -- "${TMP_ROOT}"' "${runner}"
grep -F 'task-owned diagnostics follow' "${runner}"

echo "authorization-policy PostgreSQL process restart runner isolation contract passed"
