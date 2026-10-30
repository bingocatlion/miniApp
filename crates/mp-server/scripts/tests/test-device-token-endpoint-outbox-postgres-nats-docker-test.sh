#!/usr/bin/env bash
set -euo pipefail

runner="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/device-token-endpoint-outbox-postgres-nats-docker-test.sh"
test -x "${runner}"
grep -F -- 'device_token_endpoint_outbox_postgres_nats_contract_test' "${runner}" >/dev/null
grep -F -- 'postgres_endpoint_outbox_delivers_opaque_invalidation_after_broker_ack' "${runner}" >/dev/null
grep -F -- 'create_device_token_endpoints/up.sql' "${runner}" >/dev/null
grep -F -- 'CARGO_TARGET_DIR' "${runner}" >/dev/null
echo "device-token-endpoint PostgreSQL/NATS runner contract passed"
