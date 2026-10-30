#!/usr/bin/env bash
set -euo pipefail

ENV_FILE=""
ALLOW_MEMORY_PROTOCOL_BACKEND=false

usage() {
  cat <<'EOF'
Usage:
  backend/scripts/validate-prod-integration-env.sh --env <file> [--allow-memory-protocol-backend]

Required checks:
  - DATABASE_BACKEND in {postgres,mysql,sqlite}
  - BILLING_ENFORCEMENT_ENABLED is true
  - BILLING_QUOTA_SQL_PERSISTENCE_ENABLED is true (fallback alias: BILLING_QUOTA_DB_PERSIST_ENABLED)
  - BILLING_QUOTA_PERSIST_PATH is non-empty
  - PROTOCOL_STORAGE_BACKEND is non-empty (default disallow "memory")
  - DATABASE_POOL_MAX_SIZE and DATABASE_POOL_MIN_IDLE are positive integers (min_idle <= max_size)
  - SDK_ALLOW_PLACEHOLDER_RPC_TRANSPORT is false
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --env)
      ENV_FILE="$2"
      shift 2
      ;;
    --allow-memory-protocol-backend)
      ALLOW_MEMORY_PROTOCOL_BACKEND=true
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

if [[ -z "${ENV_FILE}" ]]; then
  echo "ERROR: --env is required" >&2
  usage >&2
  exit 1
fi

if [[ ! -f "${ENV_FILE}" ]]; then
  echo "ERROR: env file not found: ${ENV_FILE}" >&2
  exit 1
fi

# shellcheck disable=SC1090
set -a
source "${ENV_FILE}"
set +a

trim() {
  local value="$1"
  value="${value#"${value%%[![:space:]]*}"}"
  value="${value%"${value##*[![:space:]]}"}"
  printf '%s' "${value}"
}

to_lower() {
  printf '%s' "$1" | tr '[:upper:]' '[:lower:]'
}

is_true_like() {
  local v
  v="$(to_lower "$(trim "$1")")"
  [[ "${v}" == "1" || "${v}" == "true" || "${v}" == "yes" || "${v}" == "on" ]]
}

is_false_like() {
  local v
  v="$(to_lower "$(trim "$1")")"
  [[ "${v}" == "0" || "${v}" == "false" || "${v}" == "no" || "${v}" == "off" ]]
}

is_positive_int() {
  local v
  v="$(trim "$1")"
  [[ "${v}" =~ ^[1-9][0-9]*$ ]]
}

declare -a invalid=()
declare -a warnings=()

database_backend="$(to_lower "$(trim "${DATABASE_BACKEND:-}")")"
case "${database_backend}" in
  postgres|mysql|sqlite) ;;
  *) invalid+=("DATABASE_BACKEND(invalid:${DATABASE_BACKEND:-<empty>})") ;;
esac

if ! is_true_like "${BILLING_ENFORCEMENT_ENABLED:-}"; then
  invalid+=("BILLING_ENFORCEMENT_ENABLED(expected true-like, got:${BILLING_ENFORCEMENT_ENABLED:-<empty>})")
fi

billing_quota_sql_persist_enabled="$(trim "${BILLING_QUOTA_SQL_PERSISTENCE_ENABLED:-}")"
if [[ -z "${billing_quota_sql_persist_enabled}" ]]; then
  billing_quota_sql_persist_enabled="$(trim "${BILLING_QUOTA_DB_PERSIST_ENABLED:-}")"
  if [[ -n "${billing_quota_sql_persist_enabled}" ]]; then
    warnings+=("BILLING_QUOTA_DB_PERSIST_ENABLED is deprecated; use BILLING_QUOTA_SQL_PERSISTENCE_ENABLED")
  fi
fi
if ! is_true_like "${billing_quota_sql_persist_enabled}"; then
  invalid+=("BILLING_QUOTA_SQL_PERSISTENCE_ENABLED(expected true-like, got:${billing_quota_sql_persist_enabled:-<empty>})")
fi

billing_persist_path="$(trim "${BILLING_QUOTA_PERSIST_PATH:-}")"
if [[ -z "${billing_persist_path}" ]]; then
  invalid+=("BILLING_QUOTA_PERSIST_PATH(empty)")
fi

protocol_storage_backend="$(to_lower "$(trim "${PROTOCOL_STORAGE_BACKEND:-}")")"
if [[ -z "${protocol_storage_backend}" ]]; then
  invalid+=("PROTOCOL_STORAGE_BACKEND(empty)")
elif [[ "${protocol_storage_backend}" == "memory" && "${ALLOW_MEMORY_PROTOCOL_BACKEND}" != "true" ]]; then
  invalid+=("PROTOCOL_STORAGE_BACKEND(memory_disallowed_without_flag)")
fi

database_pool_max_size="$(trim "${DATABASE_POOL_MAX_SIZE:-}")"
database_pool_min_idle="$(trim "${DATABASE_POOL_MIN_IDLE:-}")"
if ! is_positive_int "${database_pool_max_size}"; then
  invalid+=("DATABASE_POOL_MAX_SIZE(expected positive integer, got:${DATABASE_POOL_MAX_SIZE:-<empty>})")
fi
if ! is_positive_int "${database_pool_min_idle}"; then
  invalid+=("DATABASE_POOL_MIN_IDLE(expected positive integer, got:${DATABASE_POOL_MIN_IDLE:-<empty>})")
fi
if is_positive_int "${database_pool_max_size}" && is_positive_int "${database_pool_min_idle}"; then
  if (( database_pool_min_idle > database_pool_max_size )); then
    invalid+=("DATABASE_POOL_MIN_IDLE(>${DATABASE_POOL_MAX_SIZE})")
  fi
fi

sdk_allow_placeholder="$(trim "${SDK_ALLOW_PLACEHOLDER_RPC_TRANSPORT:-}")"
if [[ -z "${sdk_allow_placeholder}" && -n "${ALLOW_PLACEHOLDER_RPC_TRANSPORT:-}" ]]; then
  sdk_allow_placeholder="$(trim "${ALLOW_PLACEHOLDER_RPC_TRANSPORT}")"
  warnings+=("ALLOW_PLACEHOLDER_RPC_TRANSPORT is deprecated; use SDK_ALLOW_PLACEHOLDER_RPC_TRANSPORT")
fi
if ! is_false_like "${sdk_allow_placeholder}"; then
  invalid+=("SDK_ALLOW_PLACEHOLDER_RPC_TRANSPORT(expected false-like, got:${sdk_allow_placeholder:-<empty>})")
fi

if [[ "${database_backend}" == "sqlite" ]]; then
  warnings+=("DATABASE_BACKEND=sqlite: ensure production capacity and backup policy are explicitly approved")
fi

if [[ "${#invalid[@]}" -gt 0 ]]; then
  echo "Production integration env validation: FAIL"
  echo "env_file: ${ENV_FILE}"
  echo "invalid:"
  for item in "${invalid[@]}"; do
    echo "  - ${item}"
  done
  if [[ "${#warnings[@]}" -gt 0 ]]; then
    echo "warnings:"
    for item in "${warnings[@]}"; do
      echo "  - ${item}"
    done
  fi
  exit 2
fi

echo "Production integration env validation: PASS"
echo "env_file: ${ENV_FILE}"
echo "database_backend: ${database_backend}"
echo "protocol_storage_backend: ${protocol_storage_backend}"
echo "database_pool_max_size: ${database_pool_max_size}"
echo "database_pool_min_idle: ${database_pool_min_idle}"
if [[ "${#warnings[@]}" -gt 0 ]]; then
  echo "warnings:"
  for item in "${warnings[@]}"; do
    echo "  - ${item}"
  done
fi
