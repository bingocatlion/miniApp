#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "${script_dir}/../../.." && pwd)"
mongo_repo="${repo_root}/backend/src/repository/mongo_impl/device_profile.rs"
scylla_repo="${repo_root}/backend/src/repository/scylla_impl/device_profile.rs"
mongo_init="${repo_root}/backend/deploy/init/init_mongodb.js"
scylla_init="${repo_root}/backend/deploy/init/init_scylla.cql"
mongo_migration="${repo_root}/backend/migrations/2026-08-13-000028_create_device_profile_records/up.mongodb.js"
scylla_migration="${repo_root}/backend/migrations/2026-08-13-000028_create_device_profile_records/up.scylla.cql"

! grep -F 'ensure_indexes' "${mongo_repo}" >/dev/null
! grep -F 'create_index' "${mongo_repo}" >/dev/null
! grep -F 'init_schema' "${scylla_repo}" >/dev/null
! grep -F 'CREATE TABLE IF NOT EXISTS device_profile_records' "${scylla_repo}" >/dev/null

grep -F "db.createCollection('device_profile_records'" "${mongo_init}" >/dev/null
grep -F "db.device_profile_records.createIndex" "${mongo_init}" >/dev/null
grep -F 'CREATE TABLE IF NOT EXISTS device_profile_records' "${scylla_init}" >/dev/null
grep -F "db.createCollection('device_profile_records'" "${mongo_migration}" >/dev/null
grep -F 'CREATE TABLE IF NOT EXISTS device_profile_records' "${scylla_migration}" >/dev/null

echo "device profile schema bootstrap contract passed"
