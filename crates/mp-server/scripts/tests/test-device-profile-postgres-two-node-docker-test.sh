#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
runner="${script_dir}/../device-profile-postgres-two-node-docker-test.sh"
contract="${script_dir}/../../src/bin/device_profile_postgres_two_node_contract.rs"

test -x "${runner}"
grep -F -- '--bin device_profile_postgres_two_node_contract' "${runner}"
grep -F 'DEVICE_PROFILE_POSTGRES_TWO_NODE_PHASE=create' "${runner}"
grep -F 'DEVICE_PROFILE_POSTGRES_TWO_NODE_PHASE=node_b_read' "${runner}"
grep -F 'DEVICE_PROFILE_POSTGRES_TWO_NODE_PHASE=node_a_recover' "${runner}"
grep -F 'DATABASE_URL=' "${runner}"
grep -F 'CARGO_TARGET_DIR' "${runner}"
grep -F 'create_auth_session_outbox/up.sql' "${contract}"
grep -F 'create_authorization_policy_event_outbox/up.sql' "${contract}"
grep -F 'auth_session_outbox must stay empty' "${contract}"
grep -F 'authorization_policy_event_outbox must stay empty' "${contract}"
grep -F 'mod handler_support' "${contract}"
grep -F 'invoke_cancelled_handler' "${contract}"
grep -F 'invoke_deadline_handler' "${contract}"
grep -F 'RPC_CANCELLED' "${contract}"
grep -F 'RPC_DEADLINE_EXCEEDED' "${contract}"
grep -F 'profile must stay absent after cancelled InitConnection' "${contract}"
grep -F 'profile must stay absent after deadline InitConnection' "${contract}"

echo "DeviceProfile PostgreSQL two-node runner isolation contract passed"
