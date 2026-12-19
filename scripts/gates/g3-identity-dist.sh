#!/usr/bin/env bash
# F3 14.1 identity and distribution acceptance, shared by CI and local Docker.
set -euo pipefail

if [[ $# -ne 1 || -z "$1" ]]; then
  echo "Usage: bash scripts/gates/g3-identity-dist.sh <report-directory>" >&2
  exit 2
fi

mkdir -p "$1"
report="$(cd "$1" && pwd)"
root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"

failed=0
# Preserve every phase's output, even when one test group fails.
run() {
  local phase="$1"
  shift
  if "$@" 2>&1 | tee "$report/$phase.log"; then
    return 0
  fi
  failed=1
}

run postgres scripts/migrate/test-env.sh run -- \
  scripts/test/run-cargo-test-strict.sh --label g3-identity-dist -- \
  cargo test --locked -p mp-server --features redis-cache --no-fail-fast \
  --test casbin_integration_test --test casbin_domain_isolation_test \
  --test host_app_repository_postgres_contract_test --test device_key_repository_postgres_contract_test \
  --test manifest_token_repository_postgres_contract_test --test launch_ticket_repository_postgres_contract_test \
  --test device_session_repository_postgres_contract_test --test device_registration_route_postgres_contract_test \
  --test host_session_repository_postgres_contract_test --test release_snapshot_postgres_contract_test \
  --test launch_check_device_postgres_contract_test --test launch_check_decision_test \
  -- --test-threads=1

run rust-bucketing cargo test --locked -p mp-dist --test manifest_bucketing_test
run origin-and-cdn cargo test --locked -p mp-server --features redis-cache --lib storage::cdn::tests
run sdk-launch cargo test --locked -p mp-sdk-core --test bridge_fixtures --test platform_device_session
run portable-bucketing bash scripts/gates/manifest-bucketing/check.sh

exit "$failed"
