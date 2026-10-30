#!/usr/bin/env bash
set -euo pipefail

# Phase-1 smoke checks for backend single-node rollout.
#
# Usage:
#   BACKEND_BASE_URL=http://127.0.0.1:8080 \
#   BILLING_WEBHOOK_SECRET=xxx \
#   ./scripts/phase1-smoke.sh
#
# Optional controls:
#   SMOKE_METRICS_PATH=/metrics
#   SMOKE_AUDIT_HEALTH_PATH=/api/v1/audit/health
#   SMOKE_PUSH_REQUIRED=true|false
#   SMOKE_AUDIT_OPTIONAL=true|false

BASE_URL="${BACKEND_BASE_URL:-http://127.0.0.1:8080}"
READINESS_PATH="${SMOKE_READINESS_PATH:-/api/v1/health/ready}"
METRICS_PATH="${SMOKE_METRICS_PATH:-${MONITORING_METRICS_PATH:-/metrics}}"
AUDIT_HEALTH_PATH="${SMOKE_AUDIT_HEALTH_PATH:-/api/v1/audit/health}"
BILLING_WEBHOOK_PATH="${SMOKE_BILLING_WEBHOOK_PATH:-/api/v1/billing/webhook}"
BILLING_SECRET="${BILLING_WEBHOOK_SECRET:-}"
APP_ID="${SMOKE_APP_ID:-1}"
SMOKE_PUSH_REQUIRED="${SMOKE_PUSH_REQUIRED:-false}"
SMOKE_AUDIT_OPTIONAL="${SMOKE_AUDIT_OPTIONAL:-true}"

pass_count=0
fail_count=0
skip_count=0

TMP_DIR="$(mktemp -d)"
READINESS_BODY="${TMP_DIR}/readiness.json"
METRICS_BODY="${TMP_DIR}/metrics.txt"
AUDIT_BODY="${TMP_DIR}/audit.json"
BILLING_BODY="${TMP_DIR}/billing.json"
BILLING_BODY_REPLAY="${TMP_DIR}/billing_replay.json"

cleanup_tmp() {
  rm -rf "${TMP_DIR}"
}
trap cleanup_tmp EXIT

to_lower() {
  printf "%s" "$1" | tr '[:upper:]' '[:lower:]'
}

is_true() {
  case "$(to_lower "${1:-}")" in
    1|true|yes|on) return 0 ;;
    *) return 1 ;;
  esac
}

pass() {
  echo "[PASS] $1"
  pass_count=$((pass_count + 1))
}

fail() {
  echo "[FAIL] $1"
  fail_count=$((fail_count + 1))
}

skip() {
  echo "[SKIP] $1"
  skip_count=$((skip_count + 1))
}

run_check() {
  local name="$1"
  shift
  set +e
  "$@"
  local rc=$?
  set -e
  if [[ "${rc}" -eq 0 ]]; then
    pass "${name}"
    return 0
  fi

  if [[ "${rc}" -eq 2 ]]; then
    skip "${name}"
  else
    fail "${name}"
  fi
}

http_get_status() {
  local url="$1"
  local output_file="$2"
  curl -sS --max-time 15 -o "${output_file}" -w "%{http_code}" "${url}" || true
}

readiness_check() {
  local code
  code=$(http_get_status "${BASE_URL}${READINESS_PATH}" "${READINESS_BODY}")
  if [[ "${code}" != "200" ]]; then
    echo "  detail: readiness status=${code}, url=${BASE_URL}${READINESS_PATH}"
    return 1
  fi

  if ! grep -Eq '"status"[[:space:]]*:[[:space:]]*"ready"' "${READINESS_BODY}"; then
    echo "  detail: readiness body does not contain status=ready"
    return 1
  fi
}

metrics_endpoint_check() {
  local code
  code=$(http_get_status "${BASE_URL}${METRICS_PATH}" "${METRICS_BODY}")
  if [[ "${code}" != "200" ]]; then
    echo "  detail: metrics status=${code}, url=${BASE_URL}${METRICS_PATH}"
    return 1
  fi
}

metrics_key_check() {
  local key="$1"
  [[ -f "${METRICS_BODY}" ]] || return 1
  grep -Eq "^${key}[[:space:]]" "${METRICS_BODY}"
}

metrics_cleanup_family_check() {
  local required_keys
  required_keys=(
    "updates_cleanup_queue_size"
    "updates_cleanup_executed_total"
    "updates_cleanup_failed_total"
  )
  local key
  for key in "${required_keys[@]}"; do
    if ! metrics_key_check "${key}"; then
      echo "  detail: missing metric key ${key}"
      return 1
    fi
  done
}

positive_int() {
  local value="$1"
  [[ "${value}" =~ ^[0-9]+$ ]] && [[ "${value}" -gt 0 ]]
}

cleanup_cron_config_check() {
  local scan_interval="${UPDATES_CLEANUP_SCAN_INTERVAL_MINUTES:-60}"
  local batch_size="${UPDATES_CLEANUP_BATCH_SIZE:-100}"
  local retry_limit="${UPDATES_CLEANUP_TASK_RETRY_LIMIT:-3}"
  local timeout_seconds="${UPDATES_CLEANUP_TASK_TIMEOUT_SECONDS:-300}"
  local poll_interval="${UPDATES_CLEANUP_POLL_INTERVAL_SECONDS:-10}"

  if ! positive_int "${scan_interval}"; then
    echo "  detail: invalid UPDATES_CLEANUP_SCAN_INTERVAL_MINUTES=${scan_interval}"
    return 1
  fi
  if ! positive_int "${batch_size}"; then
    echo "  detail: invalid UPDATES_CLEANUP_BATCH_SIZE=${batch_size}"
    return 1
  fi
  if ! positive_int "${retry_limit}"; then
    echo "  detail: invalid UPDATES_CLEANUP_TASK_RETRY_LIMIT=${retry_limit}"
    return 1
  fi
  if ! positive_int "${timeout_seconds}"; then
    echo "  detail: invalid UPDATES_CLEANUP_TASK_TIMEOUT_SECONDS=${timeout_seconds}"
    return 1
  fi
  if ! positive_int "${poll_interval}"; then
    echo "  detail: invalid UPDATES_CLEANUP_POLL_INTERVAL_SECONDS=${poll_interval}"
    return 1
  fi

  echo "  detail: cleanup cron config scan=${scan_interval}m batch=${batch_size} retry=${retry_limit} timeout=${timeout_seconds}s poll=${poll_interval}s"
}

audit_health_check() {
  local code
  code=$(http_get_status "${BASE_URL}${AUDIT_HEALTH_PATH}" "${AUDIT_BODY}")
  if [[ "${code}" == "200" ]]; then
    return 0
  fi

  if [[ "${code}" == "404" ]] && is_true "${SMOKE_AUDIT_OPTIONAL}"; then
    echo "  detail: audit health endpoint not exposed in this profile (404)"
    return 2
  fi

  echo "  detail: audit health status=${code}, url=${BASE_URL}${AUDIT_HEALTH_PATH}"
  return 1
}

billing_post() {
  local payload="$1"
  local body_file="$2"
  local sig
  sig=$(printf "%s" "${payload}" | openssl dgst -sha256 -hmac "${BILLING_SECRET}" | awk '{print $2}')

  curl -sS --max-time 15 -o "${body_file}" -w "%{http_code}" \
    -X POST "${BASE_URL}${BILLING_WEBHOOK_PATH}" \
    -H "Content-Type: application/json" \
    -H "X-Webhook-Signature: ${sig}" \
    -d "${payload}" || true
}

billing_webhook_check() {
  if [[ -z "${BILLING_SECRET}" ]]; then
    echo "  detail: BILLING_WEBHOOK_SECRET not set"
    return 2
  fi
  if ! command -v openssl >/dev/null 2>&1; then
    echo "  detail: openssl is required for billing signature smoke"
    return 1
  fi

  local ts payload code replay_code
  ts="$(date +%s)"
  payload='{"event_id":"smoke-'"${ts}"'","event_type":"subscription_updated","app_id":'"${APP_ID}"',"tier":"pro","timestamp":'"${ts}"'}'

  code=$(billing_post "${payload}" "${BILLING_BODY}")
  if [[ "${code}" != "200" ]]; then
    echo "  detail: first webhook status=${code}"
    return 1
  fi

  if ! grep -q "webhook_processed" "${BILLING_BODY}"; then
    echo "  detail: first webhook response missing webhook_processed marker"
    return 1
  fi

  replay_code=$(billing_post "${payload}" "${BILLING_BODY_REPLAY}")
  if [[ "${replay_code}" != "200" ]]; then
    echo "  detail: replay webhook status=${replay_code}"
    return 1
  fi
}

push_credentials_check() {
  local fcm_key="${FCM_SERVER_KEY:-}"
  local apns_key_id="${APNS_KEY_ID:-}"
  local apns_team_id="${APNS_TEAM_ID:-}"
  local apns_private_key_path="${APNS_PRIVATE_KEY_PATH:-}"
  local apns_topic="${APNS_TOPIC:-}"
  local apns_env="${APNS_ENVIRONMENT:-}"
  local has_fcm=0
  local has_apns=0

  if [[ -n "${fcm_key}" ]]; then
    has_fcm=1
  fi

  if [[ -n "${apns_key_id}${apns_team_id}${apns_private_key_path}${apns_topic}" ]]; then
    if [[ -z "${apns_key_id}" || -z "${apns_team_id}" || -z "${apns_private_key_path}" || -z "${apns_topic}" ]]; then
      echo "  detail: APNS config incomplete (need APNS_KEY_ID/APNS_TEAM_ID/APNS_PRIVATE_KEY_PATH/APNS_TOPIC)"
      return 1
    fi
    if [[ ! -r "${apns_private_key_path}" ]]; then
      echo "  detail: APNS private key not readable at ${apns_private_key_path}"
      return 1
    fi
    if [[ -n "${apns_env}" ]]; then
      case "$(to_lower "${apns_env}")" in
        production|sandbox) ;;
        *)
          echo "  detail: invalid APNS_ENVIRONMENT=${apns_env} (expect production|sandbox)"
          return 1
          ;;
      esac
    fi
    has_apns=1
  fi

  if [[ "${has_fcm}" -eq 0 && "${has_apns}" -eq 0 ]]; then
    if is_true "${SMOKE_PUSH_REQUIRED}"; then
      echo "  detail: push credentials required but FCM/APNS not configured"
      return 1
    fi
    echo "  detail: push credentials not configured; non-blocking in current profile"
    return 2
  fi

  echo "  detail: push credentials configured (fcm=${has_fcm}, apns=${has_apns})"
}

echo "Phase1 smoke target: ${BASE_URL}"
echo "Metrics path: ${METRICS_PATH}"
echo "Readiness path: ${READINESS_PATH}"
echo

run_check "readiness endpoint returns ready" readiness_check
run_check "metrics endpoint available" metrics_endpoint_check
run_check "metrics include cleanup family" metrics_cleanup_family_check
run_check "cleanup cron config is valid" cleanup_cron_config_check
run_check "audit health endpoint" audit_health_check
run_check "billing webhook signed + replay" billing_webhook_check
run_check "push credentials profile check" push_credentials_check

echo
echo "Smoke summary: PASS=${pass_count}, FAIL=${fail_count}, SKIP=${skip_count}"

if [[ "${fail_count}" -gt 0 ]]; then
  exit 1
fi
