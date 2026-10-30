#!/usr/bin/env bash
set -uo pipefail

BACKEND_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORKSPACE_DIR="$(dirname "${BACKEND_DIR}")"

PROD_ENV_FILE=""
EXTERNAL_ENV_FILE="${WORKSPACE_DIR}/sdk-workspace/docs/evidence/external_closure_input_template_2026-04-05.env"
CHECKLIST_DOC="${WORKSPACE_DIR}/sdk-workspace/docs/SDK_发布手工验收与证据记录_2026-03-31.md"
OUT_FILE=""
STRICT_RELEASE_COUNTS=true

usage() {
  cat <<'EOF'
Usage:
  backend/scripts/run-prod-signoff-gates.sh --prod-env <file> [options]

Options:
  --prod-env <file>      Required. Env file for production integration precheck.
  --external-env <file>  External closure env file.
  --checklist-doc <file> Release checklist markdown file.
  --out <file>           Output markdown report file (default: /tmp/backend_sdk_prod_signoff_<ts>.md).
  --no-strict-counts     Do not fail on release-closure counts (open/blocked_actionable).
  -h, --help             Show help.
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --prod-env)
      PROD_ENV_FILE="$2"
      shift 2
      ;;
    --external-env)
      EXTERNAL_ENV_FILE="$2"
      shift 2
      ;;
    --checklist-doc)
      CHECKLIST_DOC="$2"
      shift 2
      ;;
    --out)
      OUT_FILE="$2"
      shift 2
      ;;
    --no-strict-counts)
      STRICT_RELEASE_COUNTS=false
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

if [[ -z "${PROD_ENV_FILE}" ]]; then
  echo "ERROR: --prod-env is required" >&2
  usage >&2
  exit 1
fi

if [[ ! -f "${PROD_ENV_FILE}" ]]; then
  echo "ERROR: prod env file not found: ${PROD_ENV_FILE}" >&2
  exit 1
fi

if [[ ! -f "${EXTERNAL_ENV_FILE}" ]]; then
  echo "ERROR: external env file not found: ${EXTERNAL_ENV_FILE}" >&2
  exit 1
fi

if [[ ! -f "${CHECKLIST_DOC}" ]]; then
  echo "ERROR: checklist doc not found: ${CHECKLIST_DOC}" >&2
  exit 1
fi

if [[ -z "${OUT_FILE}" ]]; then
  OUT_FILE="/tmp/backend_sdk_prod_signoff_$(date +%Y-%m-%d_%H%M%S).md"
fi

mkdir -p "$(dirname "${OUT_FILE}")"

run_step() {
  local step_id="$1"
  local step_name="$2"
  shift 2
  local step_log="/tmp/backend_sdk_prod_signoff_${step_id}_$(date +%Y-%m-%d_%H%M%S).log"

  echo "[$(date '+%H:%M:%S')] [${step_id}] ${step_name}"
  local step_status="FAIL"
  if "$@" >"${step_log}" 2>&1; then
    step_status="PASS"
  fi
  STEP_IDS+=("${step_id}")
  STEP_NAMES+=("${step_name}")
  STEP_STATUSES+=("${step_status}")
  STEP_LOGS+=("${step_log}")
}

extract_count() {
  local label="$1"
  local file="$2"
  awk -v prefix="- ${label}: " '
    index($0, prefix) == 1 {
      value = substr($0, length(prefix) + 1)
      gsub(/[^0-9]/, "", value)
      print value
    }
  ' "${file}" | tail -n1
}

declare -a STEP_IDS=()
declare -a STEP_NAMES=()
declare -a STEP_STATUSES=()
declare -a STEP_LOGS=()

find_step_index() {
  local target="$1"
  local idx=0
  for step_id in "${STEP_IDS[@]}"; do
    if [[ "${step_id}" == "${target}" ]]; then
      echo "${idx}"
      return 0
    fi
    idx=$((idx + 1))
  done
  echo "-1"
  return 1
}

run_step "S1" "prod env precheck" \
  bash "${BACKEND_DIR}/scripts/validate-prod-integration-env.sh" --env "${PROD_ENV_FILE}"

run_step "S2" "sdk-backend integration tests" \
  bash "${WORKSPACE_DIR}/scripts/run-sdk-backend-integration-tests.sh"

run_step "S3" "sdk-backend auth e2e" \
  bash "${WORKSPACE_DIR}/scripts/test-sdk-backend-auth-e2e.sh"

# S4 billing-protocol linkage runner removed in migration S2 (it required sqlite-backend).

run_step "S5" "external closure strict flow" \
  bash "${WORKSPACE_DIR}/scripts/run-external-closure-from-env.sh" \
  --env "${EXTERNAL_ENV_FILE}" \
  --strict

run_step "S6" "release closure status snapshot" \
  bash "${WORKSPACE_DIR}/scripts/release-closure-status.sh" \
  --doc "${CHECKLIST_DOC}"

done_count=""
open_count=""
blocked_actionable_count=""
s6_index="$(find_step_index "S6" || true)"
if [[ "${s6_index}" != "-1" && "${STEP_STATUSES[$s6_index]}" == "PASS" ]]; then
  done_count="$(extract_count "done([x])" "${STEP_LOGS[$s6_index]}")"
  open_count="$(extract_count "open([ ])" "${STEP_LOGS[$s6_index]}")"
  blocked_actionable_count="$(extract_count "blocked_actionable(excluding summary)" "${STEP_LOGS[$s6_index]}")"
fi

counts_status="PASS"
if [[ -z "${done_count}" || -z "${open_count}" || -z "${blocked_actionable_count}" ]]; then
  counts_status="FAIL"
fi
if [[ "${STRICT_RELEASE_COUNTS}" == "true" ]]; then
  if [[ "${open_count:-999}" != "0" || "${blocked_actionable_count:-999}" != "0" ]]; then
    counts_status="FAIL"
  fi
fi

overall_status="PASS"
for idx in "${!STEP_IDS[@]}"; do
  if [[ "${STEP_STATUSES[$idx]}" != "PASS" ]]; then
    overall_status="FAIL"
  fi
done
if [[ "${counts_status}" != "PASS" ]]; then
  overall_status="FAIL"
fi

{
  echo "# Backend + SDK Production Signoff Gate Report"
  echo
  echo "- generated_at: $(date '+%Y-%m-%d %H:%M:%S %Z')"
  echo "- overall_status: ${overall_status}"
  echo "- prod_env_file: ${PROD_ENV_FILE}"
  echo "- external_env_file: ${EXTERNAL_ENV_FILE}"
  echo "- checklist_doc: ${CHECKLIST_DOC}"
  echo
  echo "## Gate Results"
  for idx in "${!STEP_IDS[@]}"; do
    echo "- ${STEP_IDS[$idx]}: ${STEP_NAMES[$idx]} => ${STEP_STATUSES[$idx]}"
    echo "  log: ${STEP_LOGS[$idx]}"
  done
  echo
  echo "## Release Closure Counts"
  echo "- strict_counts_enabled: ${STRICT_RELEASE_COUNTS}"
  echo "- counts_status: ${counts_status}"
  echo "- done([x]): ${done_count:-<missing>}"
  echo "- open([ ]): ${open_count:-<missing>}"
  echo "- blocked_actionable(excluding summary): ${blocked_actionable_count:-<missing>}"
  echo
  echo "## Remaining Manual Signoff (Non-automatable)"
  echo "- Confirm external evidence links/logs are real production evidence and signed by release owner."
  echo "- Freeze and archive production env file version/hash in release record."
} > "${OUT_FILE}"

echo "Signoff report: ${OUT_FILE}"
cat "${OUT_FILE}"

if [[ "${overall_status}" != "PASS" ]]; then
  exit 2
fi
