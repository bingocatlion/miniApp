#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
PROJECT_NAME="${PROJECT_NAME:-uakweb-device-token-endpoint-outbox-postgres-nats}"
POSTGRES_CONTAINER="${PROJECT_NAME}-db"
NATS_CONTAINER="${PROJECT_NAME}-nats"
NETWORK_NAME="${PROJECT_NAME}-net"
POSTGRES_PORT="${POSTGRES_PORT:-29422}"
NATS_PORT="${NATS_PORT:-4242}"
TARGET_DIR="${CARGO_TARGET_DIR:-}"
OWN_TARGET_DIR=0
PROTOC_BIN="${PROTOC:-}"

if [[ -z "${TARGET_DIR}" ]]; then
  TARGET_DIR="$(mktemp -d /tmp/uakweb-device-token-endpoint-outbox-postgres-nats-target.XXXXXX)"
  OWN_TARGET_DIR=1
fi
for candidate in "${PROTOC_BIN}" "$(command -v protoc 2>/dev/null || true)" /usr/local/bin/protoc /opt/homebrew/bin/protoc /opt/homebrew/opt/protobuf/bin/protoc; do
  if [[ -x "${candidate}" ]]; then
    PROTOC_BIN="${candidate}"
    break
  fi
done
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
trap cleanup EXIT HUP INT TERM

docker network create "${NETWORK_NAME}" >/dev/null 2>&1 || true
docker rm -f "${POSTGRES_CONTAINER}" "${NATS_CONTAINER}" >/dev/null 2>&1 || true
docker run -d --name "${POSTGRES_CONTAINER}" --network "${NETWORK_NAME}" \
  -p "127.0.0.1:${POSTGRES_PORT}:5432" \
  -e POSTGRES_USER=uakweb -e POSTGRES_PASSWORD=uakweb123 -e POSTGRES_DB=uakweb \
  postgres:16-alpine >/dev/null
docker run -d --name "${NATS_CONTAINER}" --network "${NETWORK_NAME}" \
  -p "127.0.0.1:${NATS_PORT}:4222" nats:2-alpine -js -m 8222 >/dev/null

for _ in $(seq 1 60); do
  if docker exec "${POSTGRES_CONTAINER}" pg_isready -h 127.0.0.1 -U uakweb -d uakweb >/dev/null 2>&1 \
    && docker exec "${NATS_CONTAINER}" wget -qO- http://127.0.0.1:8222/jsz >/dev/null 2>&1; then
    docker exec -i "${POSTGRES_CONTAINER}" psql -h 127.0.0.1 -v ON_ERROR_STOP=1 -U uakweb -d uakweb \
      < "${REPO_ROOT}/backend/migrations/2026-08-20-000031_create_device_token_endpoints/up.sql" >/dev/null
    cd "${REPO_ROOT}"
    PROTOC="${PROTOC_BIN}" \
      DATABASE_URL="postgres://uakweb:uakweb123@127.0.0.1:${POSTGRES_PORT}/uakweb" \
      UAKWEB_TEST_NATS_URL="nats://127.0.0.1:${NATS_PORT}" \
      CARGO_INCREMENTAL=0 \
      CARGO_TARGET_DIR="${TARGET_DIR}" \
      cargo test --manifest-path backend/Cargo.toml --locked --no-default-features --features diesel-backend,mq-nats \
        --test device_token_endpoint_outbox_postgres_nats_contract_test \
        -- --ignored --nocapture --test-threads=1
    exit 0
  fi
  sleep 1
done

echo "PostgreSQL or NATS JetStream did not become available in time." >&2
exit 1
