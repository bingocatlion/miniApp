#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
runner="${script_dir}/../authorization-policy-event-nats-docker-test.sh"

test -x "${runner}"
grep -F 'project_name="${PROJECT_NAME:-uakweb-authorization-policy-event-nats}"' "${runner}"
grep -F 'mktemp -d /Volumes/CodeMain/tmp/uakweb-authorization-policy-event-nats.XXXXXX' "${runner}"
grep -F 'UAKWEB_TEST_NATS_URL="nats://127.0.0.1:${nats_port}"' "${runner}"
grep -F -- '--test authorization_policy_event_nats_two_node_contract_test' "${runner}"
grep -F -- '--features mq-nats' "${runner}"
grep -F 'find "${target_dir}" -depth -delete' "${runner}"
grep -F 'docker rm -f "${nats_container}"' "${runner}"

# Compile before starting the broker so a cold Cargo build cannot outlive the
# task-owned NATS container. Readiness must cover both monitor and client ports.
grep -F -- '--no-run' "${runner}"
grep -F 'nc -z -w 1 127.0.0.1 "${nats_port}"' "${runner}"
preflight_line="$(grep -n -- '--no-run' "${runner}" | head -1 | cut -d: -f1)"
docker_run_line="$(grep -n 'docker run -d --name "${nats_container}"' "${runner}" | head -1 | cut -d: -f1)"
test -n "${preflight_line}" -a -n "${docker_run_line}"
test "${preflight_line}" -lt "${docker_run_line}"

echo "authorization-policy NATS runner isolation contract passed"
