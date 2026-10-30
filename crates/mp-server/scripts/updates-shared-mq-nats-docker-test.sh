#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
PROJECT_NAME="${PROJECT_NAME:-uakweb-updates-shared-mq-nats}"
NATS_IMAGE="${NATS_IMAGE:-nats:2-alpine}"
NATS_CONTAINER="${PROJECT_NAME}-nats"
NATS_PORT="${NATS_PORT:-4222}"
NATS_MONITOR_PORT="${NATS_MONITOR_PORT:-8222}"
TMPDIR="${TMPDIR:-/Volumes/CodeMain/tmp/uakweb-cargo-tmp}"
CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/Volumes/CodeMain/tmp/uakweb-backend-shared-mq-nats-target}"

if ! docker version >/dev/null 2>&1; then
  echo "Docker daemon is not available. Start Docker Desktop or the Docker daemon, then re-run:" >&2
  echo "  bash backend/scripts/updates-shared-mq-nats-docker-test.sh" >&2
  exit 1
fi

if ! docker image inspect "${NATS_IMAGE}" >/dev/null 2>&1; then
  echo "NATS image is not available locally: ${NATS_IMAGE}" >&2
  echo "Pull it first, then re-run this script. Example:" >&2
  echo "  docker pull ${NATS_IMAGE}" >&2
  exit 1
fi

cleanup() {
  if [[ "${KEEP_NATS:-0}" != "1" ]]; then
    docker rm -f "${NATS_CONTAINER}" >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT

docker rm -f "${NATS_CONTAINER}" >/dev/null 2>&1 || true
docker run -d \
  --name "${NATS_CONTAINER}" \
  -p "127.0.0.1:${NATS_PORT}:4222" \
  -p "127.0.0.1:${NATS_MONITOR_PORT}:8222" \
  "${NATS_IMAGE}" \
  -js -m 8222 >/dev/null

echo "Waiting for NATS JetStream readiness..."
nats_ready=0
for _ in $(seq 1 60); do
  if curl -fsS "http://127.0.0.1:${NATS_MONITOR_PORT}/jsz" >/dev/null 2>&1; then
    nats_ready=1
    break
  fi
  sleep 1
done

if [[ "${nats_ready}" != "1" ]]; then
  echo "NATS JetStream did not become available in time." >&2
  docker logs "${NATS_CONTAINER}" || true
  exit 1
fi

echo "Running real NATS JetStream shared MQ updates test..."
cd "${REPO_ROOT}"
TMPDIR="${TMPDIR}" \
CARGO_TARGET_DIR="${CARGO_TARGET_DIR}" \
UAKWEB_TEST_NATS_URL="nats://127.0.0.1:${NATS_PORT}" \
EVENT_BUS_NATS_URL="nats://127.0.0.1:${NATS_PORT}" \
MQ__ENDPOINT="nats://127.0.0.1:${NATS_PORT}" \
cargo test \
  --manifest-path backend/Cargo.toml \
  --test updates_shared_mq_two_node_test \
  --features mq-nats \
  -- --ignored --nocapture --test-threads=1
