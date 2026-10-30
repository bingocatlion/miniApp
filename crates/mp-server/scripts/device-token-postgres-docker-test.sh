#!/usr/bin/env bash
set -euo pipefail

# Run the native PostgreSQL token contract against an isolated disposable database.
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
PROJECT_NAME="${PROJECT_NAME:-uakweb-device-token-postgres}"
POSTGRES_IMAGE="${POSTGRES_IMAGE:-postgres:16-alpine}"
POSTGRES_CONTAINER="${PROJECT_NAME}-db"
NETWORK_NAME="${PROJECT_NAME}-net"
POSTGRES_USER="${POSTGRES_USER:-uakweb}"
POSTGRES_PASSWORD="${POSTGRES_PASSWORD:-uakweb123}"
POSTGRES_DB="${POSTGRES_DB:-uakweb}"
POSTGRES_PORT="${POSTGRES_PORT:-15435}"
TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/uakweb-device-token-postgres-target}"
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
  echo "Docker daemon is required for the PostgreSQL device-token contract." >&2
  exit 1
fi
if ! docker image inspect "${POSTGRES_IMAGE}" >/dev/null 2>&1; then
  echo "Required image is not available locally: ${POSTGRES_IMAGE}" >&2
  exit 1
fi
if [[ -z "${PROTOC_BIN}" || ! -x "${PROTOC_BIN}" ]]; then
  echo "A usable protoc binary is required to compile im-protocol." >&2
  exit 1
fi

cleanup() {
  docker rm -f "${POSTGRES_CONTAINER}" >/dev/null 2>&1 || true
  docker network rm "${NETWORK_NAME}" >/dev/null 2>&1 || true
}
trap cleanup EXIT

docker network create "${NETWORK_NAME}" >/dev/null 2>&1 || true
docker rm -f "${POSTGRES_CONTAINER}" >/dev/null 2>&1 || true
docker run -d --name "${POSTGRES_CONTAINER}" --network "${NETWORK_NAME}" \
  -p "127.0.0.1:${POSTGRES_PORT}:5432" \
  -e POSTGRES_USER="${POSTGRES_USER}" \
  -e POSTGRES_PASSWORD="${POSTGRES_PASSWORD}" \
  -e POSTGRES_DB="${POSTGRES_DB}" \
  "${POSTGRES_IMAGE}" >/dev/null

for _ in $(seq 1 60); do
  if docker exec "${POSTGRES_CONTAINER}" pg_isready -U "${POSTGRES_USER}" -d "${POSTGRES_DB}" >/dev/null 2>&1; then
    cd "${REPO_ROOT}"
    PROTOC="${PROTOC_BIN}" DEVICE_TOKEN_POSTGRES_REQUIRED=1 \
    DATABASE_URL="postgres://${POSTGRES_USER}:${POSTGRES_PASSWORD}@127.0.0.1:${POSTGRES_PORT}/${POSTGRES_DB}" \
    CARGO_TARGET_DIR="${TARGET_DIR}" \
    cargo test --manifest-path backend/Cargo.toml --no-default-features --features diesel-backend \
      --test device_token_repository_postgres_contract_test -- --nocapture --test-threads=1
    exit 0
  fi
  sleep 1
done

echo "PostgreSQL did not become available in time." >&2
docker logs "${POSTGRES_CONTAINER}" >&2 || true
exit 1
