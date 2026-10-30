#!/usr/bin/env bash
set -euo pipefail

runner="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/device-token-endpoint-postgres-docker-test.sh"
test -x "${runner}"
grep -F -- 'device_token_endpoint_repository_postgres_contract_test' "${runner}" >/dev/null
grep -F -- 'should_round_trip_device_token_service_through_native_sql' "${runner}" >/dev/null
grep -F -- 'should_replay_encrypted_registration_after_native_sql_service_process_restart' "${runner}" >/dev/null
grep -F -- 'should_serialize_versioned_device_token_service_mutations_through_native_sql' "${runner}" >/dev/null
grep -F -- 'DATABASE_URL=' "${runner}" >/dev/null
echo "device-token-endpoint PostgreSQL runner contract passed"
