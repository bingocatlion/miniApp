#!/usr/bin/env bash
set -euo pipefail

# Runs the PostgreSQL/NATS auth-session outbox contract using only task-owned resources.
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
PROJECT_NAME="${PROJECT_NAME:-uakweb-auth-session-outbox-postgres-nats}"
POSTGRES_CONTAINER="${PROJECT_NAME}-db"
NATS_CONTAINER="${PROJECT_NAME}-nats"
NETWORK_NAME="${PROJECT_NAME}-net"
POSTGRES_PORT="${POSTGRES_PORT:-15442}"
NATS_PORT="${NATS_PORT:-4232}"
TARGET_DIR="${CARGO_TARGET_DIR:-}"
OWN_TARGET_DIR=0
PROTOC_BIN="${PROTOC:-$(command -v protoc 2>/dev/null || true)}"

if [[ -z "${TARGET_DIR}" ]]; then
  TARGET_DIR="$(mktemp -d /tmp/uakweb-auth-session-outbox-postgres-nats-target.XXXXXX)"
  OWN_TARGET_DIR=1
fi
[[ -x "${PROTOC_BIN}" ]] || { echo "A usable protoc binary is required." >&2; exit 1; }
docker version >/dev/null
docker image inspect postgres:16-alpine >/dev/null
docker image inspect nats:2-alpine >/dev/null

cleanup() {
  docker rm -f "${POSTGRES_CONTAINER}" "${NATS_CONTAINER}" >/dev/null 2>&1 || true
  docker network rm "${NETWORK_NAME}" >/dev/null 2>&1 || true
  if [[ "${OWN_TARGET_DIR}" == "1" ]]; then
    rm -rf -- "${TARGET_DIR}"
  fi
}
trap cleanup EXIT

docker network create "${NETWORK_NAME}" >/dev/null 2>&1 || true
docker rm -f "${POSTGRES_CONTAINER}" "${NATS_CONTAINER}" >/dev/null 2>&1 || true
docker run -d --name "${POSTGRES_CONTAINER}" --network "${NETWORK_NAME}" \
  -p "127.0.0.1:${POSTGRES_PORT}:5432" \
  -e POSTGRES_USER=uakweb -e POSTGRES_PASSWORD=uakweb123 -e POSTGRES_DB=uakweb \
  postgres:16-alpine >/dev/null
docker run -d --name "${NATS_CONTAINER}" --network "${NETWORK_NAME}" \
  -p "127.0.0.1:${NATS_PORT}:4222" nats:2-alpine -js -m 8222 >/dev/null

for _ in $(seq 1 60); do
  if docker exec "${POSTGRES_CONTAINER}" pg_isready -U uakweb -d uakweb >/dev/null 2>&1 \
    && docker exec "${NATS_CONTAINER}" wget -qO- http://127.0.0.1:8222/jsz >/dev/null 2>&1; then
    cd "${REPO_ROOT}"
    PROTOC="${PROTOC_BIN}" \
      DATABASE_URL="postgres://uakweb:uakweb123@127.0.0.1:${POSTGRES_PORT}/uakweb" \
      UAKWEB_TEST_NATS_URL="nats://127.0.0.1:${NATS_PORT}" \
      CARGO_TARGET_DIR="${TARGET_DIR}" \
      cargo test --quiet --manifest-path backend/Cargo.toml --no-default-features --features diesel-backend,mq-nats \
        --test auth_session_outbox_postgres_nats_two_node_contract_test -- --ignored --nocapture --test-threads=1
    exit 0
  fi
  sleep 1
done

echo "PostgreSQL or NATS did not become available in time." >&2
exit 1
