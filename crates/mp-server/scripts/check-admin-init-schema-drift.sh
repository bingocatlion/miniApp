#!/usr/bin/env bash
set -euo pipefail

BACKEND_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORKSPACE_DIR="$(dirname "${BACKEND_DIR}")"
TMP_DB="${TMP_DB:-/tmp/uakweb_admin_schema_drift_check.db}"

usage() {
  cat <<'EOF'
Usage:
  backend/scripts/check-admin-init-schema-drift.sh

Checks the commercial admin quick-start schema contract against the SQLite
fresh-init script, SQL init script text for MySQL/Postgres, and the formal
Postgres migration chain. The MySQL/Postgres checks are static so the gate
remains useful without local database services.
EOF
}

if [[ "${1:-}" == "-h" || "${1:-}" == "--help" ]]; then
  usage
  exit 0
fi

command -v sqlite3 >/dev/null 2>&1 || {
  echo "missing sqlite3" >&2
  exit 1
}

rm -f "${TMP_DB}"
sqlite3 "${TMP_DB}" ".read ${BACKEND_DIR}/deploy/init/init_sqlite.sql" >/dev/null

missing=0

require_sqlite_column() {
  local table="$1"
  local column="$2"
  local count
  count="$(sqlite3 "${TMP_DB}" "SELECT COUNT(*) FROM pragma_table_info('${table}') WHERE name='${column}';")"
  if [[ "${count}" != "1" ]]; then
    echo "sqlite missing column: ${table}.${column}"
    missing=1
  fi
}

require_sqlite_table() {
  local table="$1"
  local count
  count="$(sqlite3 "${TMP_DB}" "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='${table}';")"
  if [[ "${count}" != "1" ]]; then
    echo "sqlite missing table: ${table}"
    missing=1
  fi
}

require_mysql_pattern() {
  local pattern="$1"
  if ! grep -Eq "${pattern}" "${BACKEND_DIR}/deploy/init/init_mysql.sql"; then
    echo "mysql init missing pattern: ${pattern}"
    missing=1
  fi
}

require_mysql_column() {
  local table="$1"
  local column="$2"
  if ! awk -v table="${table}" -v column="${column}" '
    BEGIN { in_table = 0; seen = 0; found = 0 }
    $0 ~ "CREATE TABLE IF NOT EXISTS[[:space:]]+`?" table "`?[[:space:]]*\\(" {
      in_table = 1
      seen = 1
    }
    in_table && $0 ~ "(^|[[:space:],`])" column "(`)?[[:space:]]" {
      found = 1
    }
    in_table && $0 ~ "\\)[[:space:]]*(ENGINE|;)" {
      in_table = 0
    }
    END { exit (seen && found) ? 0 : 1 }
  ' "${BACKEND_DIR}/deploy/init/init_mysql.sql"; then
    echo "mysql missing column: ${table}.${column}"
    missing=1
  fi
}

require_postgres_pattern() {
  local pattern="$1"
  if ! grep -Eq "${pattern}" "${BACKEND_DIR}/deploy/init/init_postgres.sql"; then
    echo "postgres init missing pattern: ${pattern}"
    missing=1
  fi
}

require_postgres_column() {
  local table="$1"
  local column="$2"
  if grep -Eq "ALTER TABLE ${table} ADD COLUMN ${column}[[:space:]]" "${BACKEND_DIR}/deploy/init/init_postgres.sql"; then
    return 0
  fi
  if ! awk -v table="${table}" -v column="${column}" '
    BEGIN { in_table = 0; seen = 0; found = 0 }
    $0 ~ "CREATE TABLE IF NOT EXISTS[[:space:]]+" table "[[:space:]]*\\(" || \
    $0 ~ "CREATE TABLE[[:space:]]+" table "[[:space:]]*\\(" {
      in_table = 1
      seen = 1
    }
    in_table && $0 ~ "(^|[[:space:],])" column "[[:space:]]" {
      found = 1
    }
    in_table && $0 ~ "^\\);" {
      in_table = 0
    }
    END { exit (seen && found) ? 0 : 1 }
  ' "${BACKEND_DIR}/deploy/init/init_postgres.sql"; then
    echo "postgres missing column: ${table}.${column}"
    missing=1
  fi
}

require_migration_pattern() {
  local pattern="$1"
  if ! grep -REq "${pattern}" "${BACKEND_DIR}/migrations"; then
    echo "migration chain missing pattern: ${pattern}"
    missing=1
  fi
}

require_migration_column() {
  local table="$1"
  local column="$2"
  if grep -REq "ALTER TABLE ${table} ADD COLUMN ${column}[[:space:]]" "${BACKEND_DIR}/migrations"; then
    return 0
  fi
  if ! awk -v table="${table}" -v column="${column}" '
    BEGIN { in_table = 0; seen = 0; found = 0 }
    $0 ~ "CREATE TABLE IF NOT EXISTS[[:space:]]+" table "[[:space:]]*\\(" || \
    $0 ~ "CREATE TABLE[[:space:]]+" table "[[:space:]]*\\(" {
      in_table = 1
      seen = 1
    }
    in_table && $0 ~ "(^|[[:space:],])" column "[[:space:]]" {
      found = 1
    }
    in_table && $0 ~ "^\\);" {
      in_table = 0
    }
    END { exit (seen && found) ? 0 : 1 }
  ' "${BACKEND_DIR}"/migrations/*/up.sql; then
    echo "migration missing column: ${table}.${column}"
    missing=1
  fi
}

for table in \
  auth_refresh_sessions \
  admin_user_devices \
  admin_feed_posts \
  admin_feed_post_states \
  admin_feed_comment_states \
  admin_bot_accounts \
  device_push_tokens \
  feed_message_refs \
  feed_item_favorites \
  feed_item_shares \
  feed_author_follows \
  updates_dead_letters \
  billing_quotas \
  protocol_id_allocators
do
  require_sqlite_table "${table}"
  require_mysql_pattern "CREATE TABLE IF NOT EXISTS \`${table}\`"
  require_postgres_pattern "CREATE TABLE IF NOT EXISTS ${table}|CREATE TABLE ${table}"
  require_migration_pattern "CREATE TABLE IF NOT EXISTS ${table}|CREATE TABLE ${table}"
done

for spec in \
  "casbin_rule:app_id" \
  "billing_quotas:message_per_minute" \
  "billing_quotas:upload_bytes_per_day" \
  "billing_quotas:supergroup_total" \
  "billing_quotas:disabled_features" \
  "protocol_id_allocators:app_id" \
  "protocol_id_allocators:peer_type" \
  "auth_refresh_sessions:token_hash" \
  "auth_refresh_sessions:expires_at" \
  "admin_user_devices:capabilities" \
  "admin_user_devices:revoked_at" \
  "admin_feed_posts:visibility" \
  "admin_feed_post_states:reviewer_id" \
  "admin_feed_comment_states:moderator_id" \
  "admin_bot_accounts:capabilities" \
  "device_push_tokens:registered_at" \
  "feed_message_refs:source_message_id" \
  "feed_item_favorites:user_id" \
  "feed_item_shares:target" \
  "feed_author_follows:author_id" \
  "updates_dead_letters:retry_count"
do
  require_sqlite_column "${spec%%:*}" "${spec##*:}"
done

for spec in \
  "casbin_rule:app_id" \
  "billing_quotas:message_per_minute" \
  "billing_quotas:upload_bytes_per_day" \
  "protocol_id_allocators:peer_type" \
  "auth_refresh_sessions:expires_at" \
  "admin_user_devices:capabilities" \
  "admin_feed_posts:visibility" \
  "admin_feed_post_states:reviewer_id" \
  "admin_feed_comment_states:moderator_id" \
  "admin_bot_accounts:capabilities" \
  "device_push_tokens:registered_at" \
  "feed_message_refs:source_message_id" \
  "feed_item_favorites:user_id" \
  "feed_item_shares:target" \
  "feed_author_follows:author_id" \
  "updates_dead_letters:retry_count"
do
  require_mysql_column "${spec%%:*}" "${spec##*:}"
done

for spec in \
  "casbin_rule:app_id" \
  "billing_quotas:message_per_minute" \
  "billing_quotas:upload_bytes_per_day" \
  "protocol_id_allocators:peer_type" \
  "auth_refresh_sessions:expires_at" \
  "admin_user_devices:capabilities" \
  "admin_feed_posts:visibility" \
  "admin_feed_post_states:reviewer_id" \
  "admin_feed_comment_states:moderator_id" \
  "admin_bot_accounts:capabilities" \
  "device_push_tokens:registered_at" \
  "feed_message_refs:source_message_id" \
  "feed_item_favorites:user_id" \
  "feed_item_shares:target" \
  "feed_author_follows:author_id" \
  "updates_dead_letters:retry_count"
do
  require_postgres_column "${spec%%:*}" "${spec##*:}"
done

for spec in \
  "casbin_rule:app_id" \
  "billing_quotas:message_per_minute" \
  "billing_quotas:upload_bytes_per_day" \
  "protocol_id_allocators:peer_type" \
  "auth_refresh_sessions:expires_at" \
  "admin_user_devices:capabilities" \
  "admin_feed_posts:visibility" \
  "admin_feed_post_states:reviewer_id" \
  "admin_feed_comment_states:moderator_id" \
  "admin_bot_accounts:capabilities" \
  "device_push_tokens:registered_at" \
  "feed_message_refs:source_message_id" \
  "feed_item_favorites:user_id" \
  "feed_item_shares:target" \
  "feed_author_follows:author_id" \
  "updates_dead_letters:retry_count"
do
  require_migration_column "${spec%%:*}" "${spec##*:}"
done

if ! grep -Eq "rule_hash CHAR\\(64\\) GENERATED ALWAYS AS" "${BACKEND_DIR}/deploy/init/init_mysql.sql" ||
   ! grep -Eq "UNIQUE KEY uk_casbin_rule \\(rule_hash\\)" "${BACKEND_DIR}/deploy/init/init_mysql.sql"; then
  echo "mysql casbin_rule unique key must use generated rule_hash to avoid utf8mb4 key length overflow"
  missing=1
fi

if grep -Eq "UNIQUE KEY uk_casbin_rule \\(ptype, v0, v1, v2, v3, v4, v5\\)" "${BACKEND_DIR}/deploy/init/init_mysql.sql"; then
  echo "mysql unsafe long composite casbin_rule unique key detected"
  missing=1
fi

if grep -Eq "id TEXT PRIMARY KEY" "${BACKEND_DIR}/deploy/init/init_mysql.sql" ||
   ! grep -Eq "id VARCHAR\\(191\\) PRIMARY KEY" "${BACKEND_DIR}/src/updates/event_bus/dead_letter_store.rs"; then
  echo "mysql unsafe TEXT primary key detected for updates DLQ"
  missing=1
fi

if [[ "${missing}" -ne 0 ]]; then
  echo "admin init schema drift check failed"
  exit 1
fi

echo "admin init schema drift check passed"
