#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MANIFEST_PATH="${ROOT_DIR}/Cargo.toml"

usage() {
  cat <<'EOF'
Usage:
  backend/scripts/init-admin-password.sh [--username <name>] [--backend <sqlite|postgres|mysql>] [--print-password]

Environment:
  ADMIN_INITIAL_PASSWORD                Optional fixed initial password.
  ADMIN_USERNAME                        Optional admin username (default: admin).
  DATABASE_BACKEND                      Optional backend type (postgres/mysql/sqlite). CLI --backend has higher priority.
  DATABASE_URL                          Database DSN for postgres/sqlite.
  SQLITE_DATABASE_URL                   SQLite path/DSN (higher priority than DATABASE_URL for sqlite).
  MYSQL_HOST/MYSQL_PORT/MYSQL_USER/MYSQL_PASSWORD/MYSQL_DATABASE
                                        MySQL connection options when backend=mysql.
EOF
}

trim() {
  local value="$1"
  value="${value#"${value%%[![:space:]]*}"}"
  value="${value%"${value##*[![:space:]]}"}"
  printf '%s' "${value}"
}

to_lower() {
  printf '%s' "$1" | tr '[:upper:]' '[:lower:]'
}

escape_sql_literal() {
  printf "%s" "$1" | sed "s/'/''/g"
}

normalize_sqlite_path() {
  local raw="$1"
  if [[ "${raw}" == ":memory:" || "${raw}" == "sqlite::memory:" || "${raw}" == "sqlite://:memory:" ]]; then
    printf ':memory:'
    return 0
  fi
  if [[ "${raw}" == sqlite://* ]]; then
    printf '%s' "${raw#sqlite://}"
    return 0
  fi
  if [[ "${raw}" == sqlite:* ]]; then
    local rest="${raw#sqlite:}"
    printf '%s' "${rest#/}"
    return 0
  fi
  printf '%s' "${raw}"
}

generate_password() {
  if command -v openssl >/dev/null 2>&1; then
    openssl rand -base64 32 | tr -d '\n'
    return 0
  fi
  LC_ALL=C tr -dc 'A-Za-z0-9!@#%^*_+-=' </dev/urandom | head -c 32
}

build_password_hash() {
  local password="$1"
  local output
  output="$(
    cd "${ROOT_DIR}"
    ADMIN_PASSWORD="${password}" cargo run --quiet --manifest-path "${MANIFEST_PATH}" --bin hash_password -- "${password}"
  )"
  local hash
  hash="$(printf '%s\n' "${output}" | awk -F': ' '/^Hash: /{print $2; exit}')"
  if [[ -z "${hash}" ]]; then
    echo "ERROR: failed to parse hash from hash_password output" >&2
    exit 2
  fi
  printf '%s' "${hash}"
}

update_sqlite_password() {
  local username="$1"
  local hash="$2"

  command -v sqlite3 >/dev/null 2>&1 || { echo "ERROR: sqlite3 not found" >&2; exit 2; }

  local raw_db="${SQLITE_DATABASE_URL:-${DATABASE_URL:-uakweb.db}}"
  local db_path
  db_path="$(normalize_sqlite_path "$(trim "${raw_db}")")"
  if [[ -z "${db_path}" ]]; then
    echo "ERROR: sqlite db path is empty" >&2
    exit 2
  fi

  local escaped_username escaped_hash changes
  escaped_username="$(escape_sql_literal "${username}")"
  escaped_hash="$(escape_sql_literal "${hash}")"
  changes="$(
    sqlite3 "${db_path}" <<SQL
UPDATE users
SET password_hash='${escaped_hash}'
WHERE username='${escaped_username}';
SELECT changes();
SQL
  )"
  changes="$(printf '%s\n' "${changes}" | tail -n1 | tr -d '[:space:]')"
  if [[ "${changes}" != "1" ]]; then
    echo "ERROR: expected to update exactly 1 user row, got ${changes:-0} (username=${username})" >&2
    exit 3
  fi
}

update_postgres_password() {
  local username="$1"
  local hash="$2"

  command -v psql >/dev/null 2>&1 || { echo "ERROR: psql not found" >&2; exit 2; }

  local database_url="${DATABASE_URL:-}"
  if [[ -z "$(trim "${database_url}")" ]]; then
    echo "ERROR: DATABASE_URL is required for postgres backend" >&2
    exit 2
  fi

  local escaped_username escaped_hash updated_count
  escaped_username="$(escape_sql_literal "${username}")"
  escaped_hash="$(escape_sql_literal "${hash}")"
  updated_count="$(
    psql "${database_url}" -Atqc "
WITH updated AS (
  UPDATE users
  SET password_hash='${escaped_hash}'
  WHERE username='${escaped_username}'
  RETURNING 1
)
SELECT COUNT(*) FROM updated;
"
  )"
  updated_count="$(trim "${updated_count}")"
  if [[ "${updated_count}" != "1" ]]; then
    echo "ERROR: expected to update exactly 1 user row, got ${updated_count:-0} (username=${username})" >&2
    exit 3
  fi
}

update_mysql_password() {
  local username="$1"
  local hash="$2"

  command -v mysql >/dev/null 2>&1 || { echo "ERROR: mysql client not found" >&2; exit 2; }

  local host="${MYSQL_HOST:-127.0.0.1}"
  local port="${MYSQL_PORT:-3306}"
  local user="${MYSQL_USER:-root}"
  local password="${MYSQL_PASSWORD:-}"
  local database="${MYSQL_DATABASE:-}"
  if [[ -z "$(trim "${database}")" ]]; then
    echo "ERROR: MYSQL_DATABASE is required for mysql backend" >&2
    exit 2
  fi

  local escaped_username escaped_hash updated_count
  escaped_username="$(escape_sql_literal "${username}")"
  escaped_hash="$(escape_sql_literal "${hash}")"
  updated_count="$(
    MYSQL_PWD="${password}" mysql \
      --batch --skip-column-names \
      --host="${host}" --port="${port}" --user="${user}" "${database}" \
      -e "UPDATE users SET password_hash='${escaped_hash}' WHERE username='${escaped_username}'; SELECT ROW_COUNT();"
  )"
  updated_count="$(printf '%s\n' "${updated_count}" | tail -n1 | tr -d '[:space:]')"
  if [[ "${updated_count}" != "1" ]]; then
    echo "ERROR: expected to update exactly 1 user row, got ${updated_count:-0} (username=${username})" >&2
    exit 3
  fi
}

ADMIN_USERNAME="${ADMIN_USERNAME:-admin}"
BACKEND_OVERRIDE=""
PRINT_PASSWORD=false

while [[ $# -gt 0 ]]; do
  case "$1" in
    --username)
      ADMIN_USERNAME="$2"
      shift 2
      ;;
    --backend)
      BACKEND_OVERRIDE="$2"
      shift 2
      ;;
    --print-password)
      PRINT_PASSWORD=true
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
done

ADMIN_USERNAME="$(trim "${ADMIN_USERNAME}")"
if [[ -z "${ADMIN_USERNAME}" ]]; then
  echo "ERROR: admin username cannot be empty" >&2
  exit 1
fi

DATABASE_BACKEND_EFFECTIVE="${BACKEND_OVERRIDE:-${DATABASE_BACKEND:-postgres}}"
DATABASE_BACKEND_EFFECTIVE="$(to_lower "$(trim "${DATABASE_BACKEND_EFFECTIVE}")")"

ADMIN_PASSWORD="${ADMIN_INITIAL_PASSWORD:-}"
if [[ -z "$(trim "${ADMIN_PASSWORD}")" ]]; then
  ADMIN_PASSWORD="$(generate_password)"
fi

HASHED_PASSWORD="$(build_password_hash "${ADMIN_PASSWORD}")"

case "${DATABASE_BACKEND_EFFECTIVE}" in
  sqlite)
    update_sqlite_password "${ADMIN_USERNAME}" "${HASHED_PASSWORD}"
    ;;
  postgres|diesel)
    update_postgres_password "${ADMIN_USERNAME}" "${HASHED_PASSWORD}"
    ;;
  mysql)
    update_mysql_password "${ADMIN_USERNAME}" "${HASHED_PASSWORD}"
    ;;
  *)
    echo "ERROR: unsupported backend '${DATABASE_BACKEND_EFFECTIVE}' (expected sqlite/postgres/mysql)" >&2
    exit 1
    ;;
esac

echo "Admin password initialized successfully."
echo "backend=${DATABASE_BACKEND_EFFECTIVE}"
echo "username=${ADMIN_USERNAME}"
echo "password_hash=${HASHED_PASSWORD}"
if [[ "${PRINT_PASSWORD}" == "true" ]]; then
  echo "initial_password=${ADMIN_PASSWORD}"
else
  echo "initial_password=<hidden>; re-run with --print-password if needed"
fi
