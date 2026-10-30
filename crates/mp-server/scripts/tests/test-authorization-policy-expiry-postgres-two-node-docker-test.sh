#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
runner="${script_dir}/../authorization-policy-expiry-postgres-two-node-docker-test.sh"

test -x "${runner}"
grep -F 'AUTHORIZATION_POLICY_EXPIRY_POSTGRES_TWO_NODE_PHASE=create_expired' "${runner}"
grep -F 'AUTHORIZATION_POLICY_EXPIRY_POSTGRES_TWO_NODE_PHASE=node_a_claim' "${runner}"
grep -F 'AUTHORIZATION_POLICY_EXPIRY_POSTGRES_TWO_NODE_PHASE=node_b_probe' "${runner}"
grep -F 'AUTHORIZATION_POLICY_EXPIRY_POSTGRES_TWO_NODE_PHASE=recover' "${runner}"
grep -F 'UPDATES_CLUSTER_NODE_ID=postgres-expiry-node-a' "${runner}"
grep -F 'UPDATES_CLUSTER_NODE_ID=postgres-expiry-node-b' "${runner}"
grep -F -- '--bin authorization_policy_expiry_postgres_two_node_contract' "${runner}"
grep -F '2026-08-09-000027_create_authorization_policy_expiry' "${runner}"
grep -F 'TASK_TMP_DIR="${TASK_TMP_DIR:-/Volumes/CodeMain/tmp}"' "${runner}"

echo "authorization-policy expiry PostgreSQL two-node runner isolation contract passed"
