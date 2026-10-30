#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "${script_dir}/../.." && pwd)"
project_name="${PROJECT_NAME:-uakweb-device-profile-postgres-two-node}"
container="${project_name}-db"
network="${project_name}-net"
port="${POSTGRES_PORT:-29113}"
protoc_bin="${PROTOC:-$(command -v protoc 2>/dev/null || true)}"
target_dir="${CARGO_TARGET_DIR:-$(mktemp -d /private/tmp/uakweb-device-profile-postgres-two-node-target.XXXXXX)}"
owns_target=false
[[ -n "${CARGO_TARGET_DIR:-}" ]] || owns_target=true
tmp_root="$(mktemp -d /private/tmp/uakweb-device-profile-postgres-two-node.XXXXXX)"

case "${target_dir}" in
  /private/tmp/uakweb-device-profile-postgres-two-node-target.*) ;;
  *) echo "CARGO_TARGET_DIR must be a task-scoped DeviceProfile PostgreSQL target" >&2; exit 1 ;;
esac
for candidate in "${protoc_bin}" /usr/local/bin/protoc /opt/homebrew/bin/protoc /opt/homebrew/opt/protobuf/bin/protoc; do
  [[ -x "${candidate}" ]] && { protoc_bin="${candidate}"; break; }
done

cleanup() {
  docker rm -f "${container}" >/dev/null 2>&1 || true
  docker network rm "${network}" >/dev/null 2>&1 || true
  find "${tmp_root}" -depth -delete >/dev/null 2>&1 || true
  [[ "${owns_target}" == true ]] && find "${target_dir}" -depth -delete >/dev/null 2>&1 || true
}
trap cleanup EXIT HUP INT TERM

[[ -x "${protoc_bin}" ]] || { echo "A usable protoc binary is required." >&2; exit 1; }
docker version >/dev/null
docker image inspect postgres:16-alpine >/dev/null
docker network create "${network}" >/dev/null
docker run -d --name "${container}" --network "${network}" -p "127.0.0.1:${port}:5432" \
  -e POSTGRES_USER=uakweb -e POSTGRES_PASSWORD=uakweb123 -e POSTGRES_DB=uakweb postgres:16-alpine >/dev/null
for _ in $(seq 1 60); do
  docker exec "${container}" pg_isready -U uakweb -d uakweb >/dev/null 2>&1 && break
  sleep 1
done
docker exec "${container}" pg_isready -U uakweb -d uakweb >/dev/null

cd "${repo_root}"
PROTOC="${protoc_bin}" CARGO_TARGET_DIR="${target_dir}" cargo build --quiet --manifest-path backend/Cargo.toml --locked --no-default-features --features diesel-backend --bin device_profile_postgres_two_node_contract
binary_path="${target_dir}/debug/device_profile_postgres_two_node_contract"
[[ -x "${binary_path}" ]] || { echo "Missing DeviceProfile PostgreSQL two-node contract binary" >&2; exit 1; }

database_url="postgres://uakweb:uakweb123@127.0.0.1:${port}/uakweb"
common_env=(
  "DATABASE_BACKEND=postgres"
  "DATABASE_URL=${database_url}"
  "DEVICE_PROFILE_POSTGRES_TENANT_ID=$(uuidgen | tr '[:upper:]' '[:lower:]')"
  "DEVICE_PROFILE_POSTGRES_APP_ID=9721"
  "DEVICE_PROFILE_POSTGRES_USER_ID=9722"
  "DEVICE_PROFILE_POSTGRES_DEVICE_ID=9723"
)
env "${common_env[@]}" DEVICE_PROFILE_POSTGRES_TWO_NODE_PHASE=create "${binary_path}" >"${tmp_root}/create.log"
env "${common_env[@]}" DEVICE_PROFILE_POSTGRES_TWO_NODE_PHASE=node_b_read "${binary_path}" >"${tmp_root}/node-b.log"
env "${common_env[@]}" DEVICE_PROFILE_POSTGRES_TWO_NODE_PHASE=node_a_recover "${binary_path}" >"${tmp_root}/recover.log"

create_pid="$(awk -F'[ =]' '/^created pid=/{print $3}' "${tmp_root}/create.log")"
node_b_pid="$(awk -F'[ =]' '/^node_b_read pid=/{print $3}' "${tmp_root}/node-b.log")"
recover_pid="$(awk -F'[ =]' '/^node_a_recover pid=/{print $3}' "${tmp_root}/recover.log")"
for pid in "${create_pid}" "${node_b_pid}" "${recover_pid}"; do
  [[ "${pid}" =~ ^[0-9]+$ ]] || { cat "${tmp_root}"/*.log >&2; exit 1; }
done
[[ "${create_pid}" != "${node_b_pid}" && "${node_b_pid}" != "${recover_pid}" && "${create_pid}" != "${recover_pid}" ]] || {
  echo "phases must use distinct OS processes" >&2; exit 1;
}
cat "${tmp_root}"/*.log
printf 'DeviceProfile PostgreSQL two-node contract passed: create_pid=%s node_b_pid=%s recover_pid=%s\n' "${create_pid}" "${node_b_pid}" "${recover_pid}"
