#!/usr/bin/env bash
set -euo pipefail

# Verify the native PostgreSQL public Logout failure contract in owned resources.
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
RUN_ID="$(date +%s%N)"
PROJECT_NAME="uakweb-public-logout-postgres-outbox-red-${RUN_ID}"
POSTGRES_CONTAINER="${PROJECT_NAME}-db"
NETWORK_NAME="${PROJECT_NAME}-net"
POSTGRES_PORT="${POSTGRES_PORT:-15467}"
TARGET_DIR="${CARGO_TARGET_DIR:-/Volumes/CodeMain/tmp/uakweb-public-logout-postgres-outbox-red-${RUN_ID}}"
OWNS_TARGET_DIR=false
[[ -n "${CARGO_TARGET_DIR:-}" ]] || OWNS_TARGET_DIR=true
PROTOC_BIN="${PROTOC:-$(command -v protoc 2>/dev/null || true)}"

cleanup() {
  docker rm -f "${POSTGRES_CONTAINER}" >/dev/null 2>&1 || true
  docker network rm "${NETWORK_NAME}" >/dev/null 2>&1 || true
  if [[ "${OWNS_TARGET_DIR}" == true && -d "${TARGET_DIR}" ]]; then
    find "${TARGET_DIR}" -depth -delete
  fi
}
trap cleanup EXIT

[[ -x "${PROTOC_BIN}" ]] || { echo "A usable protoc binary is required." >&2; exit 1; }
docker version >/dev/null
docker image inspect postgres:16-alpine >/dev/null
mkdir -p "${TARGET_DIR}"
docker network create "${NETWORK_NAME}" >/dev/null
docker run -d --name "${POSTGRES_CONTAINER}" --network "${NETWORK_NAME}" \
  -p "127.0.0.1:${POSTGRES_PORT}:5432" \
  -e POSTGRES_USER=uakweb -e POSTGRES_PASSWORD=uakweb123 -e POSTGRES_DB=uakweb \
  postgres:16-alpine >/dev/null

for _ in $(seq 1 60); do
  docker exec "${POSTGRES_CONTAINER}" pg_isready -U uakweb -d uakweb >/dev/null 2>&1 && break
  sleep 1
done
docker exec "${POSTGRES_CONTAINER}" pg_isready -U uakweb -d uakweb >/dev/null

cd "${REPO_ROOT}"
PROTOC="${PROTOC_BIN}" \
AUTH_SESSION_PUBLIC_LOGOUT_POSTGRES_OUTBOX_RED_REQUIRED=1 \
DATABASE_URL="postgres://uakweb:uakweb123@127.0.0.1:${POSTGRES_PORT}/uakweb" \
CARGO_TARGET_DIR="${TARGET_DIR}" CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 \
cargo test --manifest-path backend/Cargo.toml --no-default-features --features diesel-backend \
  --lib api::auth::tests::should_return_503_without_revoking_when_authenticated_postgres_public_logout_outbox_fails \
  -- --exact --nocapture >"${TARGET_DIR}/test.log" 2>&1

cat "${TARGET_DIR}/test.log"
grep -E '1 passed; 0 failed; [0-9]+ filtered out' "${TARGET_DIR}/test.log" >/dev/null
! grep -F 'left: 501' "${TARGET_DIR}/test.log" >/dev/null
! grep -F 'right: 503' "${TARGET_DIR}/test.log" >/dev/null
printf 'PostgreSQL public Logout native Outbox 503 contract passed.\n'
