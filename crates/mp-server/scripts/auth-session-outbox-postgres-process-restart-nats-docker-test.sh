#!/usr/bin/env bash
set -euo pipefail

# Runs create/fail-publish/recover processes against task-owned PostgreSQL and JetStream.
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
PROJECT_NAME="${PROJECT_NAME:-uakweb-auth-session-outbox-postgres-process-restart}"
POSTGRES_CONTAINER="${PROJECT_NAME}-db"
NATS_CONTAINER="${PROJECT_NAME}-nats"
POSTGRES_PORT="${POSTGRES_PORT:-15447}"
NATS_PORT="${NATS_PORT:-4247}"
NATS_MONITOR_PORT="${NATS_MONITOR_PORT:-8247}"
POSTGRES_USER="${POSTGRES_USER:-uakweb}"
POSTGRES_PASSWORD="${POSTGRES_PASSWORD:-uakweb123}"
POSTGRES_DB="${POSTGRES_DB:-uakweb}"
PROTOC_BIN="${PROTOC:-}"
TARGET_DIR="${CARGO_TARGET_DIR:-${REPO_ROOT}/backend/target}"
BINARY_PATH="${TARGET_DIR}/debug/auth_session_outbox_postgres_process_contract"
RUN_ID="$(uuidgen | tr '[:upper:]' '[:lower:]')"
TENANT_ID="${RUN_ID}"
APP_ID="9301"
USER_ID="9302"
DEVICE_ID="9303"
PROTOCOL_SESSION_ID="9304"
AUTH_SESSION_ID="$(uuidgen | tr '[:upper:]' '[:lower:]')"
SUBJECT_PREFIX="uakweb.auth-session-postgres-process-restart.${RUN_ID//-/}"
DATABASE_URL="postgres://${POSTGRES_USER}:${POSTGRES_PASSWORD}@127.0.0.1:${POSTGRES_PORT}/${POSTGRES_DB}"
TMP_ROOT=""

if [[ -z "${PROTOC_BIN}" || ! -x "${PROTOC_BIN}" ]]; then
  for candidate in "$(command -v protoc 2>/dev/null || true)" /opt/homebrew/opt/protobuf/bin/protoc /opt/homebrew/bin/protoc /usr/local/bin/protoc; do
    if [[ -n "${candidate}" && -x "${candidate}" ]]; then
      PROTOC_BIN="${candidate}"
      break
    fi
  done
fi

cleanup() {
  docker rm -f "${POSTGRES_CONTAINER}" "${NATS_CONTAINER}" >/dev/null 2>&1 || true
  [[ -z "${TMP_ROOT}" ]] || rm -rf -- "${TMP_ROOT}"
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP

docker version >/dev/null
[[ -x "${PROTOC_BIN}" ]] || { echo "A usable protoc binary is required." >&2; exit 1; }
for image in postgres:16-alpine nats:2-alpine; do
  docker image inspect "${image}" >/dev/null
done

cd "${REPO_ROOT}"
PROTOC="${PROTOC_BIN}" CARGO_TARGET_DIR="${TARGET_DIR}" \
  cargo build --quiet --manifest-path backend/Cargo.toml --no-default-features \
    --features diesel-backend,mq-nats --bin auth_session_outbox_postgres_process_contract
[[ -x "${BINARY_PATH}" ]] || { echo "Missing process contract binary: ${BINARY_PATH}" >&2; exit 1; }

TMP_ROOT="$(mktemp -d /tmp/uakweb-auth-session-outbox-postgres-process-restart.XXXXXX)"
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
  "CARGO_TARGET_DIR=${TARGET_DIR}"
  "DATABASE_URL=${DATABASE_URL}"
  "PROTOCOL_STORAGE_BACKEND=memory"
  "UPDATES_STORAGE_BACKEND=memory"
  "UPDATES_EVENT_BUS_BACKEND=nats"
  "UPDATES_ASYNC_WRITE_ENABLED=true"
  "EVENT_BUS_NATS_URL=nats://127.0.0.1:${NATS_PORT}"
  "EVENT_BUS_NATS_SUBJECT_PREFIX=${SUBJECT_PREFIX}"
  "EVENT_BUS_NATS_JETSTREAM=true"
  "AUTH_SESSION_OUTBOX_POLL_INTERVAL_MS=10"
  "AUTH_SESSION_OUTBOX_TENANT_ID=${TENANT_ID}"
  "AUTH_SESSION_OUTBOX_APP_ID=${APP_ID}"
  "AUTH_SESSION_OUTBOX_USER_ID=${USER_ID}"
  "AUTH_SESSION_OUTBOX_DEVICE_ID=${DEVICE_ID}"
  "AUTH_SESSION_OUTBOX_PROTOCOL_SESSION_ID=${PROTOCOL_SESSION_ID}"
  "AUTH_SESSION_OUTBOX_AUTH_SESSION_ID=${AUTH_SESSION_ID}"
)

env "${common_env[@]}" AUTH_SESSION_OUTBOX_PROCESS_PHASE=create \
  "${BINARY_PATH}" >"${TMP_ROOT}/create.log"
CREATE_PID="$(awk -F'[ =]' '/^created pid=/{print $3}' "${TMP_ROOT}/create.log")"
[[ "${CREATE_PID}" =~ ^[0-9]+$ ]] || { cat "${TMP_ROOT}/create.log" >&2; exit 1; }

env "${common_env[@]}" EVENT_BUS_NATS_URL="nats://127.0.0.1:1" \
  AUTH_SESSION_OUTBOX_PROCESS_PHASE=fail_publish \
  "${BINARY_PATH}" >"${TMP_ROOT}/fail-publish.log"
FAIL_PUBLISH_PID="$(awk -F'[ =]' '/^failed_publish pid=/{print $3}' "${TMP_ROOT}/fail-publish.log")"
[[ "${FAIL_PUBLISH_PID}" =~ ^[0-9]+$ ]] || { cat "${TMP_ROOT}/fail-publish.log" >&2; exit 1; }

env "${common_env[@]}" AUTH_SESSION_OUTBOX_PROCESS_PHASE=recover \
  "${BINARY_PATH}" >"${TMP_ROOT}/recover.log"
RECOVER_PID="$(awk -F'[ =]' '/^recovered pid=/{print $3}' "${TMP_ROOT}/recover.log")"
[[ "${RECOVER_PID}" =~ ^[0-9]+$ ]] || { cat "${TMP_ROOT}/recover.log" >&2; exit 1; }
[[ "${CREATE_PID}" != "${FAIL_PUBLISH_PID}" && "${FAIL_PUBLISH_PID}" != "${RECOVER_PID}" && "${CREATE_PID}" != "${RECOVER_PID}" ]] || {
  echo "create, failed publish, and recover must use different OS processes" >&2
  exit 1
}

cat "${TMP_ROOT}/create.log" "${TMP_ROOT}/fail-publish.log" "${TMP_ROOT}/recover.log"
printf 'auth-session postgres process restart contract passed: create_pid=%s failed_publish_pid=%s recover_pid=%s app_id=%s auth_session_id=%s\n' \
  "${CREATE_PID}" "${FAIL_PUBLISH_PID}" "${RECOVER_PID}" "${APP_ID}" "${AUTH_SESSION_ID}"
