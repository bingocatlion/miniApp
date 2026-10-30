#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
PROJECT_NAME="${PROJECT_NAME:-uakweb-p2p-mailbox-postgres}"
POSTGRES_IMAGE="${POSTGRES_IMAGE:-postgres:16-alpine}"
RUST_IMAGE="${RUST_IMAGE:-}"
TEST_CONTAINER="${PROJECT_NAME}-rust-test"
POSTGRES_CONTAINER="${PROJECT_NAME}-db"
NETWORK_NAME="${PROJECT_NAME}-net"
CARGO_HOME_HOST="${CARGO_HOME_HOST:-${HOME}/.cargo}"
CARGO_TARGET_DIR_CONTAINER="${CARGO_TARGET_DIR_CONTAINER:-/tmp/uakweb-p2p-mailbox-postgres-target}"
CARGO_NET_OFFLINE="${CARGO_NET_OFFLINE:-false}"
TEST_FEATURES="${TEST_FEATURES:-diesel-backend}"
POSTGRES_USER="${POSTGRES_USER:-uakweb}"
POSTGRES_PASSWORD="${POSTGRES_PASSWORD:-uakweb123}"
POSTGRES_DB="${POSTGRES_DB:-uakweb}"

if ! docker version >/dev/null 2>&1; then
  echo "Docker daemon is not available. Start Docker Desktop or the Docker daemon, then re-run:" >&2
  echo "  bash backend/scripts/p2p-mailbox-postgres-docker-test.sh" >&2
  exit 1
fi

if [[ -z "${RUST_IMAGE}" ]]; then
  if docker image inspect uakweb-ffmpeg-libvpx-builder:bookworm >/dev/null 2>&1; then
    RUST_IMAGE="uakweb-ffmpeg-libvpx-builder:bookworm"
  else
    RUST_IMAGE="rust:1.88-bookworm"
  fi
fi

if ! docker image inspect "${POSTGRES_IMAGE}" >/dev/null 2>&1; then
  echo "PostgreSQL image is not available locally: ${POSTGRES_IMAGE}" >&2
  echo "Pull it first, then re-run this script. Example:" >&2
  echo "  docker pull ${POSTGRES_IMAGE}" >&2
  exit 1
fi

cleanup() {
  docker rm -f "${TEST_CONTAINER}" "${POSTGRES_CONTAINER}" >/dev/null 2>&1 || true
  docker network rm "${NETWORK_NAME}" >/dev/null 2>&1 || true
}
trap cleanup EXIT

docker network create "${NETWORK_NAME}" >/dev/null 2>&1 || true
docker rm -f "${POSTGRES_CONTAINER}" >/dev/null 2>&1 || true
docker run -d \
  --name "${POSTGRES_CONTAINER}" \
  --network "${NETWORK_NAME}" \
  -e POSTGRES_USER="${POSTGRES_USER}" \
  -e POSTGRES_PASSWORD="${POSTGRES_PASSWORD}" \
  -e POSTGRES_DB="${POSTGRES_DB}" \
  "${POSTGRES_IMAGE}" >/dev/null

echo "Waiting for PostgreSQL readiness..."
postgres_ready=0
for _ in $(seq 1 60); do
  if docker exec "${POSTGRES_CONTAINER}" pg_isready \
    -U "${POSTGRES_USER}" \
    -d "${POSTGRES_DB}" >/dev/null 2>&1; then
    postgres_ready=1
    break
  fi
  sleep 1
done

if [[ "${postgres_ready}" != "1" ]]; then
  echo "PostgreSQL did not become available in time." >&2
  docker logs "${POSTGRES_CONTAINER}" || true
  exit 1
fi

cargo_cache_args=()
if [[ -d "${CARGO_HOME_HOST}" ]]; then
  cargo_cache_args=(-v "${CARGO_HOME_HOST}:/root/.cargo")
fi

echo "Running P2P mailbox PostgreSQL integration test in Linux container..."
docker run --rm \
  --name "${TEST_CONTAINER}" \
  --network "${NETWORK_NAME}" \
  "${cargo_cache_args[@]}" \
  -v "${REPO_ROOT}:/workspace" \
  -w /workspace/backend \
  -e DATABASE_URL="postgres://${POSTGRES_USER}:${POSTGRES_PASSWORD}@${POSTGRES_CONTAINER}:5432/${POSTGRES_DB}" \
  -e P2P_MAILBOX_POSTGRES_REQUIRED=1 \
  -e CARGO_TARGET_DIR="${CARGO_TARGET_DIR_CONTAINER}" \
  -e CARGO_NET_OFFLINE="${CARGO_NET_OFFLINE}" \
  -e TEST_FEATURES="${TEST_FEATURES}" \
  "${RUST_IMAGE}" \
  bash -lc '
    set -euo pipefail
    if ! command -v protoc >/dev/null 2>&1 || ! command -v pkg-config >/dev/null 2>&1 || ! pkg-config --exists mysqlclient || ! pkg-config --exists libpq || ! pkg-config --exists sqlite3; then
      if ! command -v apt-get >/dev/null 2>&1; then
        echo "Missing native build dependencies and apt-get is unavailable in RUST_IMAGE." >&2
        exit 1
      fi
      apt-get update >/dev/null
      apt-get install -y --no-install-recommends \
        default-libmysqlclient-dev \
        libpq-dev \
        libsqlite3-dev \
        pkg-config \
        protobuf-compiler >/dev/null
    fi
    cargo test --locked --features "${TEST_FEATURES}" --test p2p_mailbox_postgres_test -- --nocapture
  '
