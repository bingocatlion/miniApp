#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "${script_dir}/../.." && pwd)"
project_name="${PROJECT_NAME:-uakweb-device-profile-postgres}"
container="${project_name}-db"
network="${project_name}-net"
port="${POSTGRES_PORT:-29101}"
protoc_bin="${PROTOC:-$(command -v protoc 2>/dev/null || true)}"
target_dir="${CARGO_TARGET_DIR:-$(mktemp -d /private/tmp/uakweb-device-profile-postgres-target.XXXXXX)}"
test_filter="${DEVICE_PROFILE_TEST_FILTER:-}"
owns_target=false
[[ -n "${CARGO_TARGET_DIR:-}" ]] || owns_target=true

case "${target_dir}" in /private/tmp/uakweb-device-profile-postgres-target.*) ;; *) echo "CARGO_TARGET_DIR must be task-scoped" >&2; exit 1;; esac
[[ -x "${protoc_bin}" ]] || { echo "A usable protoc binary is required." >&2; exit 1; }
docker version >/dev/null
docker image inspect postgres:16-alpine >/dev/null

cleanup() {
  docker rm -f "${container}" >/dev/null 2>&1 || true
  docker network rm "${network}" >/dev/null 2>&1 || true
  if [[ "${owns_target}" == true ]]; then find "${target_dir}" -depth -delete >/dev/null 2>&1 || true; fi
}
trap cleanup EXIT HUP INT TERM

docker network create "${network}" >/dev/null
docker run -d --name "${container}" --network "${network}" -p "127.0.0.1:${port}:5432" -e POSTGRES_USER=uakweb -e POSTGRES_PASSWORD=uakweb123 -e POSTGRES_DB=uakweb postgres:16-alpine >/dev/null
for _ in $(seq 1 60); do docker exec "${container}" pg_isready -U uakweb -d uakweb >/dev/null 2>&1 && break; sleep 1; done
docker exec "${container}" pg_isready -U uakweb -d uakweb >/dev/null
docker exec -i "${container}" psql -v ON_ERROR_STOP=1 -U uakweb -d uakweb < "${repo_root}/backend/migrations/2026-08-13-000028_create_device_profile_records/up.sql" >/dev/null

if [[ -n "${test_filter}" ]]; then
  PROTOC="${protoc_bin}" DATABASE_BACKEND=postgres DATABASE_URL="postgres://uakweb:uakweb123@127.0.0.1:${port}/uakweb" CARGO_INCREMENTAL=0 CARGO_TARGET_DIR="${target_dir}" \
    cargo test --manifest-path "${repo_root}/backend/Cargo.toml" --locked --no-default-features --features diesel-backend --lib "${test_filter}" -- --nocapture --test-threads=1
else
  PROTOC="${protoc_bin}" DATABASE_BACKEND=postgres DATABASE_URL="postgres://uakweb:uakweb123@127.0.0.1:${port}/uakweb" CARGO_INCREMENTAL=0 CARGO_TARGET_DIR="${target_dir}" \
    cargo test --manifest-path "${repo_root}/backend/Cargo.toml" --locked --no-default-features --features diesel-backend --test device_profile_repository_postgres_contract_test -- --nocapture --test-threads=1
fi
