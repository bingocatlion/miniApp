#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)
cd "$repo_root"

export MP_TEST_ENV_NATS=1
exec scripts/migrate/test-env.sh run -- scripts/test/run-cargo-test-strict.sh \
  --label device-token-endpoint-outbox-postgres-nats -- \
  cargo test --locked -p mp-server --no-default-features --features diesel-backend,im,mq-nats \
  --test device_token_endpoint_outbox_postgres_nats_contract_test \
  -- --include-ignored --nocapture --test-threads=1
