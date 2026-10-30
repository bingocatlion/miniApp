#!/usr/bin/env bash
set -euo pipefail

BACKEND_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORKSPACE_DIR="$(dirname "${BACKEND_DIR}")"

PROD_ENV_FILE=""
EXTERNAL_ENV_FILE="${WORKSPACE_DIR}/sdk-workspace/docs/evidence/external_closure_input_template_2026-04-05.env"
CHECKLIST_DOC="${WORKSPACE_DIR}/sdk-workspace/docs/SDK_发布手工验收与证据记录_2026-03-31.md"
GATE_REPORT_OUT=""
GATE_REPORT_ARCHIVE=""
MANUAL_SIGNOFF_OUT=""
GATE_REPORT_LATEST="${BACKEND_DIR}/docs/生产上线签署门禁报告_latest.md"
MANUAL_SIGNOFF_LATEST="${BACKEND_DIR}/docs/生产上线人工签署记录_latest.md"
STRICT_COUNTS=true
ALLOW_NONPROD_LATEST=false

RELEASE_VERSION=""
EVIDENCE_OWNER=""
RELEASE_OWNER=""
EVIDENCE_NOTE=""
ENV_FREEZE_NOTE=""
FINAL_NOTE=""
CONFIRM_REAL_EVIDENCE=false
CONFIRM_RELEASE_READY=false

usage() {
  cat <<'EOF'
Usage:
  backend/scripts/run-prod-release-closure.sh --prod-env <file> [options]

Description:
  Unified production closure runner:
  1) Run signoff gates;
  2) Archive gate report into backend/docs;
  3) Optionally generate final manual signoff record when owner inputs are provided.

Options:
  --prod-env <file>          Required. Real production env file path.
  --external-env <file>      External closure env file.
  --checklist-doc <file>     Release checklist markdown file.
  --gate-report-out <file>   Temp/raw gate report path (default: /tmp/backend_sdk_prod_signoff_<ts>.md).
  --archive-report <file>    Archived gate report path (default: backend/docs/生产上线签署门禁报告_<ts>.md).
  --manual-out <file>        Manual signoff output file (default: backend/docs/生产上线人工签署记录_<ts>.md).
  --no-strict-counts         Run gate status with non-strict count mode.
  --allow-nonprod-latest     Allow updating *_latest.md pointers even when prod-env points to temp path.

  # Optional manual signoff inputs (all required together)
  --release-version <value>
  --evidence-owner <name>
  --release-owner <name>
  --evidence-note <text>
  --env-freeze-note <text>
  --final-note <text>
  --confirm-real-evidence
  --confirm-release-ready

  -h, --help                 Show help.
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
    --gate-report-out)
      GATE_REPORT_OUT="$2"
      shift 2
      ;;
    --archive-report)
      GATE_REPORT_ARCHIVE="$2"
      shift 2
      ;;
    --manual-out)
      MANUAL_SIGNOFF_OUT="$2"
      shift 2
      ;;
    --no-strict-counts)
      STRICT_COUNTS=false
      shift
      ;;
    --allow-nonprod-latest)
      ALLOW_NONPROD_LATEST=true
      shift
      ;;
    --release-version)
      RELEASE_VERSION="$2"
      shift 2
      ;;
    --evidence-owner)
      EVIDENCE_OWNER="$2"
      shift 2
      ;;
    --release-owner)
      RELEASE_OWNER="$2"
      shift 2
      ;;
    --evidence-note)
      EVIDENCE_NOTE="$2"
      shift 2
      ;;
    --env-freeze-note)
      ENV_FREEZE_NOTE="$2"
      shift 2
      ;;
    --final-note)
      FINAL_NOTE="$2"
      shift 2
      ;;
    --confirm-real-evidence)
      CONFIRM_REAL_EVIDENCE=true
      shift
      ;;
    --confirm-release-ready)
      CONFIRM_RELEASE_READY=true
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
  echo "ERROR: --prod-env is required." >&2
  usage >&2
  exit 1
fi

if [[ ! -f "${PROD_ENV_FILE}" ]]; then
  echo "ERROR: prod env file not found: ${PROD_ENV_FILE}" >&2
  exit 1
fi

timestamp="$(date +%Y-%m-%d_%H%M%S)"

if [[ -z "${GATE_REPORT_OUT}" ]]; then
  GATE_REPORT_OUT="/tmp/backend_sdk_prod_signoff_${timestamp}.md"
fi

if [[ -z "${GATE_REPORT_ARCHIVE}" ]]; then
  GATE_REPORT_ARCHIVE="${BACKEND_DIR}/docs/生产上线签署门禁报告_${timestamp}.md"
fi

if [[ -z "${MANUAL_SIGNOFF_OUT}" ]]; then
  MANUAL_SIGNOFF_OUT="${BACKEND_DIR}/docs/生产上线人工签署记录_${timestamp}.md"
fi

should_update_latest=true
if [[ "${ALLOW_NONPROD_LATEST}" != "true" ]]; then
  case "${PROD_ENV_FILE}" in
    /tmp/*|/private/tmp/*|/var/folders/*)
      should_update_latest=false
      ;;
  esac
fi

echo "[1/3] Running signoff gates..."
gate_cmd=(
  bash "${BACKEND_DIR}/scripts/run-prod-signoff-gates.sh"
  --prod-env "${PROD_ENV_FILE}"
  --external-env "${EXTERNAL_ENV_FILE}"
  --checklist-doc "${CHECKLIST_DOC}"
  --out "${GATE_REPORT_OUT}"
)
if [[ "${STRICT_COUNTS}" != "true" ]]; then
  gate_cmd+=(--no-strict-counts)
fi
"${gate_cmd[@]}"

mkdir -p "$(dirname "${GATE_REPORT_ARCHIVE}")"
cp "${GATE_REPORT_OUT}" "${GATE_REPORT_ARCHIVE}"

echo "[2/3] Gate report archived:"
echo "  ${GATE_REPORT_ARCHIVE}"
if [[ "${should_update_latest}" == "true" ]]; then
  cp "${GATE_REPORT_ARCHIVE}" "${GATE_REPORT_LATEST}"
  echo "  latest: ${GATE_REPORT_LATEST}"
else
  echo "  latest: skipped (non-production env path: ${PROD_ENV_FILE})"
fi

manual_fields_count=0
[[ -n "${RELEASE_VERSION}" ]] && manual_fields_count=$((manual_fields_count + 1))
[[ -n "${EVIDENCE_OWNER}" ]] && manual_fields_count=$((manual_fields_count + 1))
[[ -n "${RELEASE_OWNER}" ]] && manual_fields_count=$((manual_fields_count + 1))
[[ "${CONFIRM_REAL_EVIDENCE}" == "true" ]] && manual_fields_count=$((manual_fields_count + 1))
[[ "${CONFIRM_RELEASE_READY}" == "true" ]] && manual_fields_count=$((manual_fields_count + 1))

if [[ "${manual_fields_count}" -eq 0 ]]; then
  echo "[3/3] Manual signoff skipped (owner inputs not provided)."
  echo "To finalize, run:"
  echo "  bash ${BACKEND_DIR}/scripts/finalize-prod-signoff-record.sh \\"
  echo "    --prod-env ${PROD_ENV_FILE} \\"
  echo "    --gate-report ${GATE_REPORT_ARCHIVE} \\"
  echo "    --release-version <release-version> \\"
  echo "    --evidence-owner <name> \\"
  echo "    --release-owner <name> \\"
  echo "    --confirm-real-evidence \\"
  echo "    --confirm-release-ready \\"
  echo "    --out ${MANUAL_SIGNOFF_OUT}"
  exit 0
fi

if [[ -z "${RELEASE_VERSION}" || -z "${EVIDENCE_OWNER}" || -z "${RELEASE_OWNER}" ]]; then
  echo "ERROR: manual signoff options are partially provided; require release-version/evidence-owner/release-owner." >&2
  exit 1
fi

if [[ "${CONFIRM_REAL_EVIDENCE}" != "true" || "${CONFIRM_RELEASE_READY}" != "true" ]]; then
  echo "ERROR: manual signoff requires both --confirm-real-evidence and --confirm-release-ready." >&2
  exit 1
fi

echo "[3/3] Generating manual signoff record..."
manual_cmd=(
  bash "${BACKEND_DIR}/scripts/finalize-prod-signoff-record.sh"
  --prod-env "${PROD_ENV_FILE}"
  --gate-report "${GATE_REPORT_ARCHIVE}"
  --release-version "${RELEASE_VERSION}"
  --evidence-owner "${EVIDENCE_OWNER}"
  --release-owner "${RELEASE_OWNER}"
  --confirm-real-evidence
  --confirm-release-ready
  --out "${MANUAL_SIGNOFF_OUT}"
)
if [[ -n "${EVIDENCE_NOTE}" ]]; then
  manual_cmd+=(--evidence-note "${EVIDENCE_NOTE}")
fi
if [[ -n "${ENV_FREEZE_NOTE}" ]]; then
  manual_cmd+=(--env-freeze-note "${ENV_FREEZE_NOTE}")
fi
if [[ -n "${FINAL_NOTE}" ]]; then
  manual_cmd+=(--final-note "${FINAL_NOTE}")
fi
"${manual_cmd[@]}"

echo "Manual signoff archived:"
echo "  ${MANUAL_SIGNOFF_OUT}"
if [[ "${should_update_latest}" == "true" ]]; then
  cp "${MANUAL_SIGNOFF_OUT}" "${MANUAL_SIGNOFF_LATEST}"
  echo "  latest: ${MANUAL_SIGNOFF_LATEST}"
else
  echo "  latest: skipped (non-production env path: ${PROD_ENV_FILE})"
fi
