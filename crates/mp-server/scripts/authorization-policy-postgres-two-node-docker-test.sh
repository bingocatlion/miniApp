#!/usr/bin/env bash
set -euo pipefail

# Runs two independent ProtocolServer lifecycles against one PostgreSQL
# outbox. Node B must not claim while node A's lease is valid, then recovers
# the event after node A exits and the lease expires.
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
PROJECT_NAME="${PROJECT_NAME:-uakweb-authorization-policy-postgres-two-node}"
POSTGRES_CONTAINER="${PROJECT_NAME}-db"
NATS_CONTAINER="${PROJECT_NAME}-nats"
POSTGRES_PORT="${POSTGRES_PORT:-15488}"
NATS_PORT="${NATS_PORT:-4288}"
NATS_MONITOR_PORT="${NATS_MONITOR_PORT:-8288}"
TASK_TMP_DIR="${TASK_TMP_DIR:-/Volumes/CodeMain/tmp}"
PROTOC_BIN="${PROTOC:-$(command -v protoc 2>/dev/null || true)}"
RUN_ID="$(uuidgen | tr '[:upper:]' '[:lower:]')"
if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
  TARGET_DIR="${CARGO_TARGET_DIR}"
else
  TARGET_DIR="$(mktemp -d "${TASK_TMP_DIR}/uakweb-authorization-policy-postgres-two-node-target.XXXXXX")"
fi
OWNS_TARGET_DIR=false
[[ -n "${CARGO_TARGET_DIR:-}" ]] || OWNS_TARGET_DIR=true
TMP_ROOT=""

[[ "${TASK_TMP_DIR}" == /Volumes/CodeMain/tmp || "${TASK_TMP_DIR}" == /Volumes/CodeMain/tmp/* ]] || { echo "TASK_TMP_DIR must be within /Volumes/CodeMain/tmp" >&2; exit 1; }
case "${TARGET_DIR}" in /Volumes/CodeMain/tmp|/Volumes/CodeMain/tmp/*) ;; *) echo "CARGO_TARGET_DIR must be within /Volumes/CodeMain/tmp" >&2; exit 1;; esac

cleanup() {
  cleanup_status=$?
  if [[ ${cleanup_status} -ne 0 && -n "${TMP_ROOT}" ]]; then
    echo "authorization-policy PostgreSQL two-node contract failed; diagnostics follow" >&2
    find "${TMP_ROOT}" -maxdepth 1 -type f -name '*.log' -exec sh -c 'echo "--- $1" >&2; cat "$1" >&2' _ {} \; 2>/dev/null || true
    docker logs --tail 120 "${POSTGRES_CONTAINER}" >&2 || true
    docker logs --tail 120 "${NATS_CONTAINER}" >&2 || true
  fi
  docker rm -f "${POSTGRES_CONTAINER}" "${NATS_CONTAINER}" >/dev/null 2>&1 || true
  [[ -z "${TMP_ROOT}" ]] || rm -rf -- "${TMP_ROOT}"
  [[ "${OWNS_TARGET_DIR}" == true ]] || return 0
  rm -rf -- "${TARGET_DIR}"
}
trap cleanup EXIT HUP INT TERM

docker version >/dev/null
if [[ -z "${PROTOC_BIN}" || ! -x "${PROTOC_BIN}" ]]; then
  for candidate in /opt/homebrew/opt/protobuf/bin/protoc /opt/homebrew/bin/protoc /usr/local/bin/protoc; do
    [[ -x "${candidate}" ]] && { PROTOC_BIN="${candidate}"; break; }
  done
fi
[[ -x "${PROTOC_BIN}" ]] || { echo "A usable protoc binary is required." >&2; exit 1; }
for image in postgres:16-alpine nats:2-alpine; do docker image inspect "${image}" >/dev/null; done

cd "${REPO_ROOT}"
PROTOC="${PROTOC_BIN}" CARGO_TARGET_DIR="${TARGET_DIR}" cargo build --quiet --manifest-path backend/Cargo.toml --no-default-features --features diesel-backend,mq-nats --bin authorization_policy_postgres_two_node_contract
BINARY_PATH="${TARGET_DIR}/debug/authorization_policy_postgres_two_node_contract"
[[ -x "${BINARY_PATH}" ]] || { echo "Missing contract binary: ${BINARY_PATH}" >&2; exit 1; }

TMP_ROOT="$(mktemp -d "${TASK_TMP_DIR}/uakweb-authorization-policy-postgres-two-node.XXXXXX")"
docker run -d --name "${POSTGRES_CONTAINER}" -p "127.0.0.1:${POSTGRES_PORT}:5432" -e POSTGRES_USER=uakweb -e POSTGRES_PASSWORD=uakweb123 -e POSTGRES_DB=uakweb postgres:16-alpine >/dev/null
docker run -d --name "${NATS_CONTAINER}" -p "127.0.0.1:${NATS_PORT}:4222" -p "127.0.0.1:${NATS_MONITOR_PORT}:8222" nats:2-alpine -js -m 8222 >/dev/null
for _ in $(seq 1 60); do docker exec "${POSTGRES_CONTAINER}" pg_isready -U uakweb -d uakweb >/dev/null 2>&1 && break; sleep 1; done
docker exec "${POSTGRES_CONTAINER}" pg_isready -U uakweb -d uakweb >/dev/null
for _ in $(seq 1 60); do curl -fsS "http://127.0.0.1:${NATS_MONITOR_PORT}/jsz" >/dev/null 2>&1 && break; sleep 1; done
curl -fsS "http://127.0.0.1:${NATS_MONITOR_PORT}/jsz" >/dev/null

common_env=(
  "DATABASE_URL=postgres://uakweb:uakweb123@127.0.0.1:${POSTGRES_PORT}/uakweb"
  "PROTOCOL_STORAGE_BACKEND=memory" "UPDATES_STORAGE_BACKEND=memory" "UPDATES_EVENT_BUS_BACKEND=nats" "UPDATES_ASYNC_WRITE_ENABLED=true"
  "EVENT_BUS_NATS_URL=nats://127.0.0.1:${NATS_PORT}" "EVENT_BUS_NATS_SUBJECT_PREFIX=uakweb.policy-postgres-two-node.${RUN_ID//-/}" "EVENT_BUS_NATS_JETSTREAM=true"
  "AUTHORIZATION_POLICY_EVENT_OUTBOX_POLL_INTERVAL_MS=60000" "AUTHORIZATION_POLICY_POSTGRES_TENANT_ID=${RUN_ID}" "AUTHORIZATION_POLICY_POSTGRES_APP_ID=9701" "AUTHORIZATION_POLICY_POSTGRES_USER_ID=9702"
)

env "${common_env[@]}" AUTHORIZATION_POLICY_POSTGRES_TWO_NODE_PHASE=create "${BINARY_PATH}" >"${TMP_ROOT}/create.log"
env "${common_env[@]}" UPDATES_CLUSTER_NODE_ID=postgres-policy-node-a AUTHORIZATION_POLICY_POSTGRES_TWO_NODE_PHASE=node_a_claim "${BINARY_PATH}" >"${TMP_ROOT}/node-a.log" &
NODE_A_PID=$!
sleep 1
env "${common_env[@]}" UPDATES_CLUSTER_NODE_ID=postgres-policy-node-b AUTHORIZATION_POLICY_POSTGRES_TWO_NODE_PHASE=node_b_probe "${BINARY_PATH}" >"${TMP_ROOT}/node-b-probe.log"
wait "${NODE_A_PID}"
sleep 3
env "${common_env[@]}" AUTHORIZATION_POLICY_EVENT_OUTBOX_POLL_INTERVAL_MS=10 UPDATES_CLUSTER_NODE_ID=postgres-policy-node-b AUTHORIZATION_POLICY_POSTGRES_TWO_NODE_PHASE=recover "${BINARY_PATH}" >"${TMP_ROOT}/recover.log"
CREATE_PID="$(awk -F'[ =]' '/^created pid=/{print $3}' "${TMP_ROOT}/create.log")"
NODE_A_CONTRACT_PID="$(awk -F'[ =]' '/^node_a_claimed pid=/{print $3}' "${TMP_ROOT}/node-a.log")"
NODE_B_PROBE_PID="$(awk -F'[ =]' '/^node_b_probe pid=/{print $3}' "${TMP_ROOT}/node-b-probe.log")"
RECOVER_PID="$(awk -F'[ =]' '/^recovered pid=/{print $3}' "${TMP_ROOT}/recover.log")"
for pid in "${CREATE_PID}" "${NODE_A_CONTRACT_PID}" "${NODE_B_PROBE_PID}" "${RECOVER_PID}"; do
  [[ "${pid}" =~ ^[0-9]+$ ]] || { cat "${TMP_ROOT}"/*.log >&2; exit 1; }
done
[[ "${CREATE_PID}" != "${NODE_A_CONTRACT_PID}" && "${NODE_A_CONTRACT_PID}" != "${NODE_B_PROBE_PID}" && "${NODE_B_PROBE_PID}" != "${RECOVER_PID}" ]] || { echo "phases must use distinct OS processes" >&2; exit 1; }
cat "${TMP_ROOT}"/*.log
printf 'authorization-policy PostgreSQL two-node contract passed: create_pid=%s node_a_pid=%s node_b_probe_pid=%s recover_pid=%s\n' "${CREATE_PID}" "${NODE_A_CONTRACT_PID}" "${NODE_B_PROBE_PID}" "${RECOVER_PID}"
