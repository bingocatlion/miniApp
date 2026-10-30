#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
runner="${script_dir}/../authorization-policy-postgres-two-node-docker-test.sh"

test -x "${runner}"
grep -F 'AUTHORIZATION_POLICY_POSTGRES_TWO_NODE_PHASE=node_a_claim' "${runner}"
grep -F 'AUTHORIZATION_POLICY_POSTGRES_TWO_NODE_PHASE=node_b_probe' "${runner}"
grep -F 'AUTHORIZATION_POLICY_POSTGRES_TWO_NODE_PHASE=recover' "${runner}"
grep -F 'UPDATES_CLUSTER_NODE_ID=postgres-policy-node-a' "${runner}"
grep -F 'UPDATES_CLUSTER_NODE_ID=postgres-policy-node-b' "${runner}"
grep -F -- '--bin authorization_policy_postgres_two_node_contract' "${runner}"
grep -F 'TASK_TMP_DIR="${TASK_TMP_DIR:-/Volumes/CodeMain/tmp}"' "${runner}"

echo "authorization-policy PostgreSQL two-node runner isolation contract passed"
