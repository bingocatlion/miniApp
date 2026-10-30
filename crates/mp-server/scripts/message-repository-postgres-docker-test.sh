#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
PROJECT_NAME="${PROJECT_NAME:-uakweb-message-repository-postgres}"
POSTGRES_IMAGE="${POSTGRES_IMAGE:-postgres:16-alpine}"
RUST_IMAGE="${RUST_IMAGE:-}"
TEST_CONTAINER="${PROJECT_NAME}-rust-test"
POSTGRES_CONTAINER="${PROJECT_NAME}-db"
NETWORK_NAME="${PROJECT_NAME}-net"
CARGO_HOME_HOST="${CARGO_HOME_HOST:-${HOME}/.cargo}"
CARGO_HOME_CONTAINER="${CARGO_HOME_CONTAINER:-/root/.cargo}"
CARGO_TARGET_DIR_CONTAINER="${CARGO_TARGET_DIR_CONTAINER:-/tmp/uakweb-message-repository-postgres-target}"
CARGO_TARGET_DIR_HOST="${CARGO_TARGET_DIR_HOST:-}"
POSTGRES_DATA_DIR_HOST="${POSTGRES_DATA_DIR_HOST:-${REPO_ROOT}/.tmp/docker-postgres/${PROJECT_NAME}}"
TEST_TMP_DIR_HOST="${TEST_TMP_DIR_HOST:-${REPO_ROOT}/.tmp/docker-tmp/${PROJECT_NAME}}"
APT_LISTS_DIR_HOST="${APT_LISTS_DIR_HOST:-${REPO_ROOT}/.tmp/docker-apt/${PROJECT_NAME}/lists}"
APT_ARCHIVES_DIR_HOST="${APT_ARCHIVES_DIR_HOST:-${REPO_ROOT}/.tmp/docker-apt/${PROJECT_NAME}/archives}"
CARGO_VENDOR_DIR_HOST="${CARGO_VENDOR_DIR_HOST:-}"
CARGO_VENDOR_DIR_CONTAINER="${CARGO_VENDOR_DIR_CONTAINER:-/cargo-vendor}"
CARGO_NET_OFFLINE="${CARGO_NET_OFFLINE:-false}"
CARGO_INCREMENTAL="${CARGO_INCREMENTAL:-0}"
CARGO_NET_RETRY="${CARGO_NET_RETRY:-8}"
CARGO_HTTP_MULTIPLEXING="${CARGO_HTTP_MULTIPLEXING:-false}"
CARGO_HTTP_TIMEOUT="${CARGO_HTTP_TIMEOUT:-120}"
TEST_FEATURES="${TEST_FEATURES:-diesel-backend}"
POSTGRES_USER="${POSTGRES_USER:-uakweb}"
POSTGRES_PASSWORD="${POSTGRES_PASSWORD:-uakweb123}"
POSTGRES_DB="${POSTGRES_DB:-uakweb}"
APT_MIRROR="${APT_MIRROR:-}"
APT_SECURITY_MIRROR="${APT_SECURITY_MIRROR:-}"
SKIP_NATIVE_DEPS="${SKIP_NATIVE_DEPS:-false}"
TEST_HTTP_PROXY="${TEST_HTTP_PROXY-${HTTP_PROXY-${http_proxy-}}}"
TEST_HTTP_PROXY="${TEST_HTTP_PROXY//127.0.0.1/host.docker.internal}"
TEST_HTTPS_PROXY="${TEST_HTTPS_PROXY-${HTTPS_PROXY-${https_proxy-}}}"
TEST_HTTPS_PROXY="${TEST_HTTPS_PROXY//127.0.0.1/host.docker.internal}"
TEST_ALL_PROXY="${TEST_ALL_PROXY-${ALL_PROXY-${all_proxy-}}}"
TEST_ALL_PROXY="${TEST_ALL_PROXY//127.0.0.1/host.docker.internal}"
TEST_NO_PROXY="${TEST_NO_PROXY:-${NO_PROXY:-${no_proxy:-localhost,127.0.0.1,${POSTGRES_CONTAINER}}}}"
unset HTTP_PROXY HTTPS_PROXY ALL_PROXY NO_PROXY http_proxy https_proxy all_proxy no_proxy

if ! docker ps >/dev/null 2>&1; then
  echo "Docker daemon is not available. Start Docker Desktop or the Docker daemon, then re-run:" >&2
  echo "  bash backend/scripts/message-repository-postgres-docker-test.sh" >&2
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
  rm -rf "${POSTGRES_DATA_DIR_HOST}" >/dev/null 2>&1 || true
  rm -rf "${TEST_TMP_DIR_HOST}" "${APT_LISTS_DIR_HOST}" "${APT_ARCHIVES_DIR_HOST}" >/dev/null 2>&1 || true
}
trap cleanup EXIT

docker network create "${NETWORK_NAME}" >/dev/null 2>&1 || true
docker rm -f "${POSTGRES_CONTAINER}" >/dev/null 2>&1 || true
rm -rf "${POSTGRES_DATA_DIR_HOST}"
mkdir -p "${POSTGRES_DATA_DIR_HOST}"
rm -rf "${TEST_TMP_DIR_HOST}" "${APT_LISTS_DIR_HOST}" "${APT_ARCHIVES_DIR_HOST}"
mkdir -p "${TEST_TMP_DIR_HOST}" "${APT_LISTS_DIR_HOST}/partial" "${APT_ARCHIVES_DIR_HOST}/partial"
docker run -d \
  --name "${POSTGRES_CONTAINER}" \
  --network "${NETWORK_NAME}" \
  -v "${POSTGRES_DATA_DIR_HOST}:/var/lib/postgresql/data" \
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
  cargo_cache_args=(-v "${CARGO_HOME_HOST}:${CARGO_HOME_CONTAINER}")
fi
target_cache_args=()
if [[ -n "${CARGO_TARGET_DIR_HOST}" ]]; then
  mkdir -p "${CARGO_TARGET_DIR_HOST}"
  target_cache_args=(-v "${CARGO_TARGET_DIR_HOST}:${CARGO_TARGET_DIR_CONTAINER}")
fi
vendor_args=()
if [[ -n "${CARGO_VENDOR_DIR_HOST}" ]]; then
  vendor_args=(-v "${CARGO_VENDOR_DIR_HOST}:${CARGO_VENDOR_DIR_CONTAINER}:ro")
fi
cargo_http_env_args=()
while IFS='=' read -r env_name _; do
  if [[ "${env_name}" == CARGO_HTTP_* ]]; then
    cargo_http_env_args+=(-e "${env_name}")
  fi
done < <(env)

is_retryable_failure() {
  local log_file="$1"
  if grep -Eiq 'test result: FAILED|panicked at tests/|^failures:$' "${log_file}"; then
    return 1
  fi
  grep -Eiq \
    '(^|[^0-9])(429|502)([^0-9]|$)|Too Many Requests|Bad Gateway|Unable to fetch some archives|spurious network error|failed to download|download of .* failed|timeout|timed out|Connection reset|connection reset|Connection refused|connection refused|temporarily unavailable|Temporary failure|TLS handshake|HTTP/2 stream|early EOF|unexpected EOF|Broken pipe|broken pipe' \
    "${log_file}"
}

run_rust_test() {
  docker rm -f "${TEST_CONTAINER}" >/dev/null 2>&1 || true
  docker run --rm \
    --name "${TEST_CONTAINER}" \
    --network "${NETWORK_NAME}" \
    ${cargo_cache_args[@]+"${cargo_cache_args[@]}"} \
    ${target_cache_args[@]+"${target_cache_args[@]}"} \
    ${vendor_args[@]+"${vendor_args[@]}"} \
    ${cargo_http_env_args[@]+"${cargo_http_env_args[@]}"} \
    -v "${REPO_ROOT}:/workspace" \
    -v "${TEST_TMP_DIR_HOST}:/tmp" \
    -v "${APT_LISTS_DIR_HOST}:/var/lib/apt/lists" \
    -v "${APT_ARCHIVES_DIR_HOST}:/var/cache/apt/archives" \
    -w /workspace/backend \
    -e DATABASE_URL="postgres://${POSTGRES_USER}:${POSTGRES_PASSWORD}@${POSTGRES_CONTAINER}:5432/${POSTGRES_DB}" \
    -e MESSAGE_REPOSITORY_POSTGRES_REQUIRED=1 \
    -e CARGO_TARGET_DIR="${CARGO_TARGET_DIR_CONTAINER}" \
    -e CARGO_HOME="${CARGO_HOME_CONTAINER}" \
    -e CARGO_NET_OFFLINE="${CARGO_NET_OFFLINE}" \
    -e CARGO_INCREMENTAL="${CARGO_INCREMENTAL}" \
    -e CARGO_NET_RETRY="${CARGO_NET_RETRY}" \
    -e CARGO_HTTP_MULTIPLEXING="${CARGO_HTTP_MULTIPLEXING}" \
    -e CARGO_HTTP_TIMEOUT="${CARGO_HTTP_TIMEOUT}" \
    -e TEST_FEATURES="${TEST_FEATURES}" \
    -e APT_MIRROR="${APT_MIRROR}" \
    -e APT_SECURITY_MIRROR="${APT_SECURITY_MIRROR}" \
    -e SKIP_NATIVE_DEPS="${SKIP_NATIVE_DEPS}" \
    -e TEST_HTTP_PROXY="${TEST_HTTP_PROXY}" \
    -e TEST_HTTPS_PROXY="${TEST_HTTPS_PROXY}" \
    -e TEST_ALL_PROXY="${TEST_ALL_PROXY}" \
    -e TEST_NO_PROXY="${TEST_NO_PROXY}" \
    -e CARGO_VENDOR_DIR_CONTAINER="${CARGO_VENDOR_DIR_CONTAINER}" \
    "${RUST_IMAGE}" \
    bash -lc '
      set -euo pipefail
      source /workspace/backend/scripts/p2p-call-docker-bootstrap.sh
      if [[ -n "${CARGO_VENDOR_DIR_CONTAINER:-}" && -d "${CARGO_VENDOR_DIR_CONTAINER}" ]]; then
        mkdir -p "${CARGO_HOME:-/root/.cargo}"
        {
          echo "[source.crates-io]"
          echo "replace-with = \"vendored-sources\""
          echo
          echo "[source.vendored-sources]"
          echo "directory = \"${CARGO_VENDOR_DIR_CONTAINER}\""
        } > "${CARGO_HOME:-/root/.cargo}/config.toml"
      fi
      if [[ -n "$TEST_HTTP_PROXY" ]]; then export HTTP_PROXY="$TEST_HTTP_PROXY" http_proxy="$TEST_HTTP_PROXY"; fi
      if [[ -n "$TEST_HTTPS_PROXY" ]]; then export HTTPS_PROXY="$TEST_HTTPS_PROXY" https_proxy="$TEST_HTTPS_PROXY"; fi
      if [[ -n "$TEST_ALL_PROXY" ]]; then export ALL_PROXY="$TEST_ALL_PROXY" all_proxy="$TEST_ALL_PROXY"; fi
      if [[ -n "$TEST_NO_PROXY" ]]; then export NO_PROXY="$TEST_NO_PROXY" no_proxy="$TEST_NO_PROXY"; fi
      if [[ "${SKIP_NATIVE_DEPS}" != "true" ]]; then
        ensure_backend_native_deps false
      fi
      cargo test --locked --no-default-features --features "${TEST_FEATURES}" --test message_repository_postgres_contract_test -- --nocapture --test-threads=1
    '
}

echo "Running MessageRepository PostgreSQL contract test in Linux container..."
test_log="$(mktemp -t message-repository-postgres-test.XXXXXX.log)"
if ! run_rust_test 2>&1 | tee "${test_log}"; then
  status="${PIPESTATUS[0]}"
  if is_retryable_failure "${test_log}"; then
    echo "Transient test container failure detected; retrying once..." >&2
    retry_log="$(mktemp -t message-repository-postgres-test-retry.XXXXXX.log)"
    if ! run_rust_test 2>&1 | tee "${retry_log}"; then
      retry_status="${PIPESTATUS[0]}"
      rm -f "${test_log}" "${retry_log}"
      exit "${retry_status}"
    fi
    rm -f "${retry_log}"
  else
    rm -f "${test_log}"
    exit "${status}"
  fi
fi
rm -f "${test_log}"
