#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
PROJECT_NAME="${PROJECT_NAME:-uakweb-moderation-outbox-postgres-nats}"
POSTGRES_IMAGE="${POSTGRES_IMAGE:-postgres:16-alpine}"
NATS_IMAGE="${NATS_IMAGE:-nats:2-alpine}"
RUST_IMAGE="${RUST_IMAGE:-uakweb-ffmpeg-libvpx-builder:bookworm}"
POSTGRES_CONTAINER="${PROJECT_NAME}-db"
NATS_CONTAINER="${PROJECT_NAME}-nats"
NETWORK_NAME="${PROJECT_NAME}-net"
POSTGRES_USER="${POSTGRES_USER:-uakweb}"
POSTGRES_PASSWORD="${POSTGRES_PASSWORD:-uakweb123}"
POSTGRES_DB="${POSTGRES_DB:-uakweb}"
POSTGRES_PORT="${POSTGRES_PORT:-15434}"
NATS_PORT="${NATS_PORT:-4226}"
TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/uakweb-moderation-outbox-postgres-nats-target}"
PROTOC_BIN="${PROTOC:-}"
if [[ -z "${PROTOC_BIN}" || ! -x "${PROTOC_BIN}" ]]; then
  for candidate in "$(command -v protoc 2>/dev/null || true)" /usr/local/bin/protoc /opt/homebrew/bin/protoc; do
    if [[ -n "${candidate}" && -x "${candidate}" ]]; then
      PROTOC_BIN="${candidate}"
      break
    fi
  done
fi

if ! docker version >/dev/null 2>&1; then
  echo "Docker daemon is required for the PostgreSQL/NATS moderation outbox contract." >&2
  exit 1
fi
if [[ -z "${PROTOC_BIN}" || ! -x "${PROTOC_BIN}" ]]; then
  echo "A usable protoc binary is required to compile im-protocol." >&2
  exit 1
fi
for image in "${POSTGRES_IMAGE}" "${NATS_IMAGE}"; do
  if ! docker image inspect "${image}" >/dev/null 2>&1; then
    echo "Required image is not available locally: ${image}" >&2
    exit 1
  fi
done

cleanup() {
  docker rm -f "${POSTGRES_CONTAINER}" "${NATS_CONTAINER}" >/dev/null 2>&1 || true
  docker network rm "${NETWORK_NAME}" >/dev/null 2>&1 || true
}
trap cleanup EXIT

docker network create "${NETWORK_NAME}" >/dev/null 2>&1 || true
docker rm -f "${POSTGRES_CONTAINER}" "${NATS_CONTAINER}" >/dev/null 2>&1 || true
docker run -d --name "${POSTGRES_CONTAINER}" --network "${NETWORK_NAME}" \
  -p "127.0.0.1:${POSTGRES_PORT}:5432" \
  -e POSTGRES_USER="${POSTGRES_USER}" \
  -e POSTGRES_PASSWORD="${POSTGRES_PASSWORD}" \
  -e POSTGRES_DB="${POSTGRES_DB}" \
  "${POSTGRES_IMAGE}" >/dev/null
docker run -d --name "${NATS_CONTAINER}" --network "${NETWORK_NAME}" \
  -p "127.0.0.1:${NATS_PORT}:4222" \
  "${NATS_IMAGE}" -js -m 8222 >/dev/null

postgres_ready=false
for _ in $(seq 1 60); do
  if docker exec "${POSTGRES_CONTAINER}" pg_isready -U "${POSTGRES_USER}" -d "${POSTGRES_DB}" >/dev/null 2>&1; then
    postgres_ready=true
    break
  fi
  sleep 1
done
if [[ "${postgres_ready}" != "true" ]]; then
  echo "PostgreSQL did not become available in time." >&2
  docker logs "${POSTGRES_CONTAINER}" || true
  exit 1
fi

nats_ready=false
for _ in $(seq 1 60); do
  if docker exec "${NATS_CONTAINER}" wget -qO- http://127.0.0.1:8222/jsz >/dev/null 2>&1; then
    nats_ready=true
    break
  fi
  sleep 1
done
if [[ "${nats_ready}" != "true" ]]; then
  echo "NATS JetStream did not become available in time." >&2
  docker logs "${NATS_CONTAINER}" || true
  exit 1
fi

cd "${REPO_ROOT}"
PROTOC="${PROTOC_BIN}" \
DATABASE_URL="postgres://${POSTGRES_USER}:${POSTGRES_PASSWORD}@127.0.0.1:${POSTGRES_PORT}/${POSTGRES_DB}" \
UAKWEB_TEST_NATS_URL="nats://127.0.0.1:${NATS_PORT}" \
CARGO_TARGET_DIR="${TARGET_DIR}" \
cargo test \
  --manifest-path backend/Cargo.toml \
  --no-default-features \
  --features diesel-backend,mq-nats \
  --test moderation_report_outbox_postgres_nats_two_node_contract_test \
  -- --ignored --nocapture --test-threads=1
