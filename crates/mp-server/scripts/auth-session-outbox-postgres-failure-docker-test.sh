#!/usr/bin/env bash
set -euo pipefail

# Run the PostgreSQL-native Outbox storage-failure contract in task-owned resources.
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
PROJECT_NAME="${PROJECT_NAME:-uakweb-auth-session-outbox-postgres-failure}"
POSTGRES_CONTAINER="${PROJECT_NAME}-db"
NETWORK_NAME="${PROJECT_NAME}-net"
POSTGRES_PORT="${POSTGRES_PORT:-15446}"
TASK_TARGET_DIR="${CARGO_TARGET_DIR:-}"
OWNS_TARGET_DIR=false
if [[ -z "${TASK_TARGET_DIR}" ]]; then
  TASK_TARGET_DIR="$(mktemp -d "${TMPDIR:-/tmp}/uakweb-auth-session-outbox-postgres-failure.XXXXXX")"
  OWNS_TARGET_DIR=true
fi
PROTOC_BIN="${PROTOC:-$(command -v protoc 2>/dev/null || true)}"

[[ -x "${PROTOC_BIN}" ]] || { echo "A usable protoc binary is required." >&2; exit 1; }
docker version >/dev/null
docker image inspect postgres:16-alpine >/dev/null

cleanup() {
  docker rm -f "${POSTGRES_CONTAINER}" >/dev/null 2>&1 || true
  docker network rm "${NETWORK_NAME}" >/dev/null 2>&1 || true
  if [[ "${OWNS_TARGET_DIR}" == true ]]; then
    rm -rf "${TASK_TARGET_DIR}"
  fi
}
trap cleanup EXIT

docker network create "${NETWORK_NAME}" >/dev/null 2>&1 || true
docker run -d --name "${POSTGRES_CONTAINER}" --network "${NETWORK_NAME}" \
  -p "127.0.0.1:${POSTGRES_PORT}:5432" \
  -e POSTGRES_USER=uakweb -e POSTGRES_PASSWORD=uakweb123 -e POSTGRES_DB=uakweb \
  postgres:16-alpine >/dev/null

for _ in $(seq 1 60); do
  if docker exec "${POSTGRES_CONTAINER}" pg_isready -U uakweb -d uakweb >/dev/null 2>&1; then
    cd "${REPO_ROOT}"
    PROTOC="${PROTOC_BIN}" \
      AUTH_SESSION_OUTBOX_POSTGRES_FAILURE_REQUIRED=1 \
      DATABASE_URL="postgres://uakweb:uakweb123@127.0.0.1:${POSTGRES_PORT}/uakweb" \
      CARGO_TARGET_DIR="${TASK_TARGET_DIR}" \
      cargo test --manifest-path backend/Cargo.toml --no-default-features --features diesel-backend \
        --test auth_session_outbox_postgres_failure_contract_test -- --nocapture --test-threads=1
    exit 0
  fi
  sleep 1
done

echo "PostgreSQL did not become available in time." >&2
exit 1
