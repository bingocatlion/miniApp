#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
PROJECT_NAME="${PROJECT_NAME:-uakweb-authorization-policy-expiry-postgres-two-node}"
POSTGRES_CONTAINER="${PROJECT_NAME}-db"
POSTGRES_PORT="${POSTGRES_PORT:-15498}"
TASK_TMP_DIR="${TASK_TMP_DIR:-/Volumes/CodeMain/tmp}"
PROTOC_BIN="${PROTOC:-$(command -v protoc 2>/dev/null || true)}"
RUN_ID="$(uuidgen | tr '[:upper:]' '[:lower:]')"
TARGET_DIR="${CARGO_TARGET_DIR:-$(mktemp -d /private/tmp/uakweb-authorization-policy-expiry-postgres-two-node-target.XXXXXX)}"
OWNS_TARGET_DIR=false
[[ -n "${CARGO_TARGET_DIR:-}" ]] || OWNS_TARGET_DIR=true
TMP_ROOT=""

[[ "${TASK_TMP_DIR}" == /Volumes/CodeMain/tmp || "${TASK_TMP_DIR}" == /Volumes/CodeMain/tmp/* ]] || { echo "TASK_TMP_DIR must be within /Volumes/CodeMain/tmp" >&2; exit 1; }
case "${TARGET_DIR}" in /private/tmp/uakweb-authorization-policy-expiry-postgres-two-node-target.*) ;; *) echo "CARGO_TARGET_DIR must be a task-scoped /private/tmp/uakweb-authorization-policy-expiry-postgres-two-node-target directory" >&2; exit 1;; esac
for candidate in "${PROTOC_BIN}" /usr/local/bin/protoc /opt/homebrew/bin/protoc /opt/homebrew/opt/protobuf/bin/protoc; do [[ -x "${candidate}" ]] && { PROTOC_BIN="${candidate}"; break; }; done

cleanup() {
  docker rm -f "${POSTGRES_CONTAINER}" >/dev/null 2>&1 || true
  [[ -z "${TMP_ROOT}" ]] || rm -rf -- "${TMP_ROOT}"
  [[ "${OWNS_TARGET_DIR}" == true ]] || return 0
  rm -rf -- "${TARGET_DIR}"
}
trap cleanup EXIT HUP INT TERM

docker version >/dev/null
docker image inspect postgres:16-alpine >/dev/null
[[ -x "${PROTOC_BIN}" ]] || { echo "A usable protoc binary is required." >&2; exit 1; }
cd "${REPO_ROOT}"
PROTOC="${PROTOC_BIN}" CARGO_TARGET_DIR="${TARGET_DIR}" cargo build --quiet --manifest-path backend/Cargo.toml --no-default-features --features diesel-backend --bin authorization_policy_expiry_postgres_two_node_contract
BINARY_PATH="${TARGET_DIR}/debug/authorization_policy_expiry_postgres_two_node_contract"
[[ -x "${BINARY_PATH}" ]] || { echo "Missing PostgreSQL expiry two-node contract binary" >&2; exit 1; }

TMP_ROOT="$(mktemp -d "${TASK_TMP_DIR}/uakweb-authorization-policy-expiry-postgres-two-node.XXXXXX")"
docker run -d --name "${POSTGRES_CONTAINER}" -p "127.0.0.1:${POSTGRES_PORT}:5432" -e POSTGRES_USER=uakweb -e POSTGRES_PASSWORD=uakweb123 -e POSTGRES_DB=uakweb postgres:16-alpine >/dev/null
for _ in $(seq 1 60); do docker exec "${POSTGRES_CONTAINER}" pg_isready -U uakweb -d uakweb >/dev/null 2>&1 && break; sleep 1; done
docker exec "${POSTGRES_CONTAINER}" pg_isready -U uakweb -d uakweb >/dev/null

common_env=(
  "DATABASE_URL=postgres://uakweb:uakweb123@127.0.0.1:${POSTGRES_PORT}/uakweb"
  "PROTOCOL_STORAGE_BACKEND=memory" "UPDATES_STORAGE_BACKEND=memory"
  "AUTHORIZATION_POLICY_EXPIRY_POLL_INTERVAL_MS=10"
  "AUTHORIZATION_POLICY_EXPIRY_POSTGRES_TENANT_ID=${RUN_ID}"
  "AUTHORIZATION_POLICY_EXPIRY_POSTGRES_APP_ID=9801"
  "AUTHORIZATION_POLICY_EXPIRY_POSTGRES_USER_ID=9802"
  "AUTHORIZATION_POLICY_EXPIRY_POSTGRES_SESSION_ID=$(uuidgen | tr '[:upper:]' '[:lower:]')"
)
env "${common_env[@]}" AUTHORIZATION_POLICY_EXPIRY_POSTGRES_TWO_NODE_PHASE=create_expired "${BINARY_PATH}" >"${TMP_ROOT}/create.log"
env "${common_env[@]}" UPDATES_CLUSTER_NODE_ID=postgres-expiry-node-a AUTHORIZATION_POLICY_EXPIRY_POSTGRES_TWO_NODE_PHASE=node_a_claim "${BINARY_PATH}" >"${TMP_ROOT}/node-a.log" &
NODE_A_PID=$!
sleep 1
env "${common_env[@]}" UPDATES_CLUSTER_NODE_ID=postgres-expiry-node-b AUTHORIZATION_POLICY_EXPIRY_POSTGRES_TWO_NODE_PHASE=node_b_probe "${BINARY_PATH}" >"${TMP_ROOT}/node-b-probe.log"
wait "${NODE_A_PID}"
sleep 3
env "${common_env[@]}" UPDATES_CLUSTER_NODE_ID=postgres-expiry-node-b AUTHORIZATION_POLICY_EXPIRY_POSTGRES_TWO_NODE_PHASE=recover "${BINARY_PATH}" >"${TMP_ROOT}/recover.log"

CREATE_PID="$(awk -F'[ =]' '/^created pid=/{print $3}' "${TMP_ROOT}/create.log")"
NODE_A_CONTRACT_PID="$(awk -F'[ =]' '/^node_a_claimed pid=/{print $3}' "${TMP_ROOT}/node-a.log")"
NODE_B_PROBE_PID="$(awk -F'[ =]' '/^node_b_probe pid=/{print $3}' "${TMP_ROOT}/node-b-probe.log")"
RECOVER_PID="$(awk -F'[ =]' '/^recovered pid=/{print $3}' "${TMP_ROOT}/recover.log")"
for pid in "${CREATE_PID}" "${NODE_A_CONTRACT_PID}" "${NODE_B_PROBE_PID}" "${RECOVER_PID}"; do [[ "${pid}" =~ ^[0-9]+$ ]] || { cat "${TMP_ROOT}"/*.log >&2; exit 1; }; done
[[ "${CREATE_PID}" != "${NODE_A_CONTRACT_PID}" && "${NODE_A_CONTRACT_PID}" != "${NODE_B_PROBE_PID}" && "${NODE_B_PROBE_PID}" != "${RECOVER_PID}" ]] || { echo "phases must use distinct OS processes" >&2; exit 1; }
cat "${TMP_ROOT}"/*.log
printf 'authorization-policy expiry PostgreSQL two-node contract passed: create_pid=%s node_a_pid=%s node_b_probe_pid=%s recover_pid=%s\n' "${CREATE_PID}" "${NODE_A_CONTRACT_PID}" "${NODE_B_PROBE_PID}" "${RECOVER_PID}"
