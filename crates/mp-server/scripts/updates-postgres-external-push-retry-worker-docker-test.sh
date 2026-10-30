#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "${script_dir}/../.." && pwd)"
project_name="${PROJECT_NAME:-uakweb-updates-postgres-external-push-retry-worker}"
container="${project_name}-db"
network="${project_name}-net"
port="${POSTGRES_PORT:-29115}"
protoc_bin="${PROTOC:-$(command -v protoc 2>/dev/null || true)}"
target_dir="${CARGO_TARGET_DIR:-$(mktemp -d /private/tmp/uakweb-updates-postgres-external-push-retry-worker-target.XXXXXX)}"
owns_target=false
[[ -n "${CARGO_TARGET_DIR:-}" ]] || owns_target=true

case "${target_dir}" in
  /private/tmp/uakweb-updates-postgres-external-push-retry-worker-target.*) ;;
  *) echo "CARGO_TARGET_DIR must be task-scoped" >&2; exit 1 ;;
esac

cleanup() {
  docker rm -f "${container}" >/dev/null 2>&1 || true
  docker network rm "${network}" >/dev/null 2>&1 || true
  if [[ "${owns_target}" == true ]]; then
    find "${target_dir}" -depth -delete >/dev/null 2>&1 || true
    rmdir "${target_dir}" >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT HUP INT TERM

[[ -x "${protoc_bin}" ]] || { echo "A usable protoc binary is required." >&2; exit 1; }
docker version >/dev/null
docker image inspect postgres:16-alpine >/dev/null

docker rm -f "${container}" >/dev/null 2>&1 || true
docker network rm "${network}" >/dev/null 2>&1 || true
docker network create "${network}" >/dev/null
docker run -d --name "${container}" --network "${network}" \
  -p "127.0.0.1:${port}:5432" \
  -e POSTGRES_USER=uakweb -e POSTGRES_PASSWORD=uakweb123 -e POSTGRES_DB=uakweb \
  postgres:16-alpine >/dev/null

for _ in $(seq 1 90); do
  docker exec "${container}" pg_isready -U uakweb -d uakweb >/dev/null 2>&1 && break
  sleep 1
done
docker exec "${container}" pg_isready -U uakweb -d uakweb >/dev/null

PROTOC="${protoc_bin}" \
  UPDATES_POSTGRES_URL="postgres://uakweb:uakweb123@127.0.0.1:${port}/uakweb" \
  CARGO_INCREMENTAL=0 CARGO_TARGET_DIR="${target_dir}" \
  cargo test --manifest-path "${repo_root}/backend/Cargo.toml" --locked \
    --no-default-features --features diesel-backend \
    --test updates_postgres_runtime_test \
    postgres_external_push_retry_worker_persists_success_after_backend_reopen \
    -- --ignored --exact --nocapture --test-threads=1
