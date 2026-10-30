#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
PROJECT_NAME="${PROJECT_NAME:-uakweb-moderation-report-postgres-process-restart}"
POSTGRES_CONTAINER="${PROJECT_NAME}-db"
NATS_CONTAINER="${PROJECT_NAME}-nats"
POSTGRES_PORT="${POSTGRES_PORT:-15439}"
NATS_PORT="${NATS_PORT:-4241}"
NATS_MONITOR_PORT="${NATS_MONITOR_PORT:-8241}"
POSTGRES_USER="${POSTGRES_USER:-uakweb}"
POSTGRES_PASSWORD="${POSTGRES_PASSWORD:-uakweb123}"
POSTGRES_DB="${POSTGRES_DB:-uakweb}"
PROTOC_BIN="${PROTOC:-$(command -v protoc || true)}"
RUN_ID="$(uuidgen | tr '[:upper:]' '[:lower:]')"
TENANT_ID="${RUN_ID}"
APP_ID="9102"
REPORT_KEY="$(printf 'postgres-process-restart-%s' "${RUN_ID}" | shasum -a 256 | awk '{print $1}')"
SUBJECT_PREFIX="uakweb.moderation-postgres-process-restart.${RUN_ID//-/}"
DATABASE_URL="postgres://${POSTGRES_USER}:${POSTGRES_PASSWORD}@127.0.0.1:${POSTGRES_PORT}/${POSTGRES_DB}"

cleanup() {
  docker rm -f "${POSTGRES_CONTAINER}" "${NATS_CONTAINER}" >/dev/null 2>&1 || true
}
trap cleanup EXIT

if ! docker version >/dev/null 2>&1; then
  echo "Docker daemon is not available." >&2
  exit 1
fi
if [[ -z "${PROTOC_BIN}" || ! -x "${PROTOC_BIN}" ]]; then
  echo "A usable protoc binary is required." >&2
  exit 1
fi
for image in postgres:16-alpine nats:2-alpine; do
  if ! docker image inspect "${image}" >/dev/null 2>&1; then
    echo "Required image is not available locally: ${image}" >&2
    exit 1
  fi
done

docker rm -f "${POSTGRES_CONTAINER}" "${NATS_CONTAINER}" >/dev/null 2>&1 || true
docker run -d --name "${POSTGRES_CONTAINER}" \
  -p "127.0.0.1:${POSTGRES_PORT}:5432" \
  -e POSTGRES_USER="${POSTGRES_USER}" \
  -e POSTGRES_PASSWORD="${POSTGRES_PASSWORD}" \
  -e POSTGRES_DB="${POSTGRES_DB}" \
  postgres:16-alpine >/dev/null
docker run -d --name "${NATS_CONTAINER}" \
  -p "127.0.0.1:${NATS_PORT}:4222" \
  -p "127.0.0.1:${NATS_MONITOR_PORT}:8222" \
  nats:2-alpine -js -m 8222 >/dev/null

for _ in $(seq 1 60); do
  docker exec "${POSTGRES_CONTAINER}" pg_isready -U "${POSTGRES_USER}" -d "${POSTGRES_DB}" >/dev/null 2>&1 && break
  sleep 1
done
docker exec "${POSTGRES_CONTAINER}" pg_isready -U "${POSTGRES_USER}" -d "${POSTGRES_DB}" >/dev/null
for _ in $(seq 1 60); do
  curl -fsS "http://127.0.0.1:${NATS_MONITOR_PORT}/jsz" >/dev/null 2>&1 && break
  sleep 1
done
curl -fsS "http://127.0.0.1:${NATS_MONITOR_PORT}/jsz" >/dev/null

common_env=(
  "PROTOC=${PROTOC_BIN}"
  "CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-/tmp/uakweb-moderation-postgres-process-restart-target}"
  "DATABASE_URL=${DATABASE_URL}"
  "PROTOCOL_STORAGE_BACKEND=memory"
  "UPDATES_STORAGE_BACKEND=memory"
  "UPDATES_EVENT_BUS_BACKEND=nats"
  "UPDATES_ASYNC_WRITE_ENABLED=true"
  "EVENT_BUS_NATS_URL=nats://127.0.0.1:${NATS_PORT}"
  "EVENT_BUS_NATS_SUBJECT_PREFIX=${SUBJECT_PREFIX}"
  "EVENT_BUS_NATS_JETSTREAM=true"
  "MQ__ENDPOINT=nats://127.0.0.1:${NATS_PORT}"
  "MQ__NATS__SUBJECT_PREFIX=${SUBJECT_PREFIX}"
  "MQ__NATS__USE_JETSTREAM=true"
  "MODERATION_REPORT_OUTBOX_POLL_INTERVAL_MS=10"
  "MODERATION_REPORT_OUTBOX_TENANT_ID=${TENANT_ID}"
  "MODERATION_REPORT_OUTBOX_APP_ID=${APP_ID}"
)

TMP_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/uakweb-moderation-postgres-process-restart.XXXXXX")"
trap 'rm -rf "${TMP_ROOT}"; cleanup' EXIT
cd "${REPO_ROOT}"
env "${common_env[@]}" \
  MODERATION_REPORT_OUTBOX_PROCESS_PHASE=create \
  MODERATION_REPORT_OUTBOX_KEY="${REPORT_KEY}" \
  cargo run --quiet --manifest-path backend/Cargo.toml --no-default-features \
    --features diesel-backend,mq-nats --bin moderation_report_outbox_postgres_process_contract >"${TMP_ROOT}/create.log"

CREATE_PID="$(awk -F'[ =]' '/^created pid=/{print $3}' "${TMP_ROOT}/create.log")"
REPORT_ID="$(awk -F'[ =]' '/^created pid=/{print $5}' "${TMP_ROOT}/create.log")"
[[ "${CREATE_PID}" =~ ^[0-9]+$ ]] || { cat "${TMP_ROOT}/create.log" >&2; exit 1; }
[[ "${REPORT_ID}" =~ ^[0-9]+$ ]] || { cat "${TMP_ROOT}/create.log" >&2; exit 1; }

env "${common_env[@]}" \
  MODERATION_REPORT_OUTBOX_PROCESS_PHASE=recover \
  MODERATION_REPORT_OUTBOX_REPORT_ID="${REPORT_ID}" \
  cargo run --quiet --manifest-path backend/Cargo.toml --no-default-features \
    --features diesel-backend,mq-nats --bin moderation_report_outbox_postgres_process_contract >"${TMP_ROOT}/recover.log"

RECOVER_PID="$(awk -F'[ =]' '/^recovered pid=/{print $3}' "${TMP_ROOT}/recover.log")"
[[ "${RECOVER_PID}" =~ ^[0-9]+$ ]] || { cat "${TMP_ROOT}/recover.log" >&2; exit 1; }
[[ "${CREATE_PID}" != "${RECOVER_PID}" ]] || {
  echo "create and recover must execute in separate processes" >&2
  exit 1
}
cat "${TMP_ROOT}/create.log" "${TMP_ROOT}/recover.log"
printf 'postgres process restart contract passed: create_pid=%s recover_pid=%s report_id=%s\n' \
  "${CREATE_PID}" "${RECOVER_PID}" "${REPORT_ID}"
