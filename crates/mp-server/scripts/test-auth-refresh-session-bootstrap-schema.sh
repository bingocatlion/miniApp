#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "${script_dir}/../.." && pwd)"
db_path="$(mktemp "${TMPDIR:-/tmp}/uakweb-auth-refresh-schema.XXXXXX.sqlite")"
trap 'rm -f "$db_path"' EXIT

sqlite3 "$db_path" < "$repo_root/backend/deploy/init/init_sqlite.sql" >/dev/null

for column in app_id device_id protocol_session_id auth_session_id token_prefix; do
  if ! sqlite3 "$db_path" 'PRAGMA table_info(auth_refresh_sessions);' | awk -F'|' '{ print $2 }' | grep -Fx "$column" >/dev/null; then
    echo "auth_refresh_sessions bootstrap is missing required column: $column" >&2
    exit 1
  fi
done

for index in idx_auth_refresh_sessions_app_auth idx_auth_refresh_sessions_scope; do
  if ! sqlite3 "$db_path" 'PRAGMA index_list(auth_refresh_sessions);' | awk -F'|' '{ print $2 }' | grep -Fx "$index" >/dev/null; then
    echo "auth_refresh_sessions bootstrap is missing required index: $index" >&2
    exit 1
  fi
done

echo "auth refresh session bootstrap schema contract passed"
