#!/usr/bin/env bash
set -euo pipefail

BACKEND_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

CHECKLIST_TEMPLATE="${BACKEND_DIR}/docs/生产上线人工签署清单_2026-04-07.md"
GATE_REPORT=""
PROD_ENV_FILE=""
RELEASE_VERSION=""
EVIDENCE_OWNER=""
RELEASE_OWNER=""
EVIDENCE_NOTE=""
ENV_FREEZE_NOTE=""
FINAL_NOTE=""
OUT_FILE=""
CONFIRM_REAL_EVIDENCE=false
CONFIRM_RELEASE_READY=false

usage() {
  cat <<'EOF'
Usage:
  backend/scripts/finalize-prod-signoff-record.sh \
    --prod-env <file> \
    --gate-report <file> \
    --release-version <value> \
    --evidence-owner <name> \
    --release-owner <name> \
    --confirm-real-evidence \
    --confirm-release-ready \
    [options]

Options:
  --prod-env <file>         Required. Real production env file path.
  --gate-report <file>      Required. Signoff gate report markdown path (must be overall_status=PASS).
  --release-version <value> Required. Release batch/version identifier.
  --evidence-owner <name>   Required. Owner signing external evidence authenticity.
  --release-owner <name>    Required. Owner signing final release approval.
  --checklist <file>        Checklist template path (default: backend/docs/生产上线人工签署清单_2026-04-07.md).
  --evidence-note <text>    Optional note for evidence signoff.
  --env-freeze-note <text>  Optional note for env freeze signoff.
  --final-note <text>       Optional final approval note.
  --out <file>              Output markdown path (default: /tmp/backend_sdk_prod_manual_signoff_<ts>.md).
  --confirm-real-evidence   Required flag to confirm evidence is real production evidence.
  --confirm-release-ready   Required flag to confirm release approval.
  -h, --help                Show help.
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --prod-env)
      PROD_ENV_FILE="$2"
      shift 2
      ;;
    --gate-report)
      GATE_REPORT="$2"
      shift 2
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
    --checklist)
      CHECKLIST_TEMPLATE="$2"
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
    --out)
      OUT_FILE="$2"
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

if [[ -z "${PROD_ENV_FILE}" || -z "${GATE_REPORT}" || -z "${RELEASE_VERSION}" || -z "${EVIDENCE_OWNER}" || -z "${RELEASE_OWNER}" ]]; then
  echo "ERROR: missing required options." >&2
  usage >&2
  exit 1
fi

if [[ "${CONFIRM_REAL_EVIDENCE}" != "true" ]]; then
  echo "ERROR: --confirm-real-evidence is required." >&2
  exit 1
fi

if [[ "${CONFIRM_RELEASE_READY}" != "true" ]]; then
  echo "ERROR: --confirm-release-ready is required." >&2
  exit 1
fi

if [[ ! -f "${PROD_ENV_FILE}" ]]; then
  echo "ERROR: prod env file not found: ${PROD_ENV_FILE}" >&2
  exit 1
fi

if [[ ! -f "${GATE_REPORT}" ]]; then
  echo "ERROR: gate report not found: ${GATE_REPORT}" >&2
  exit 1
fi

if [[ ! -f "${CHECKLIST_TEMPLATE}" ]]; then
  echo "ERROR: checklist template not found: ${CHECKLIST_TEMPLATE}" >&2
  exit 1
fi

overall_status="$(awk -F': ' '/^- overall_status: /{print $2}' "${GATE_REPORT}" | tail -n1)"
if [[ "${overall_status}" != "PASS" ]]; then
  echo "ERROR: gate report overall_status is not PASS: ${overall_status:-<missing>}" >&2
  exit 2
fi

done_count="$(awk -F': ' '/^- done\(\[x\]\): /{print $2}' "${GATE_REPORT}" | tail -n1)"
open_count="$(awk -F': ' '/^- open\(\[ \]\): /{print $2}' "${GATE_REPORT}" | tail -n1)"
blocked_actionable_count="$(awk -F': ' '/^- blocked_actionable\(excluding summary\): /{print $2}' "${GATE_REPORT}" | tail -n1)"

if [[ "${open_count:-999}" != "0" || "${blocked_actionable_count:-999}" != "0" ]]; then
  echo "ERROR: gate report counts not ready for final signoff (open=${open_count:-?}, blocked_actionable=${blocked_actionable_count:-?})" >&2
  exit 2
fi

env_sha256="$(shasum -a 256 "${PROD_ENV_FILE}" | awk '{print $1}')"
sign_time="$(date '+%Y-%m-%d %H:%M:%S %Z')"

if [[ -z "${OUT_FILE}" ]]; then
  OUT_FILE="/tmp/backend_sdk_prod_manual_signoff_$(date +%Y-%m-%d_%H%M%S).md"
fi
mkdir -p "$(dirname "${OUT_FILE}")"

{
  echo "# 生产上线人工签署记录（自动生成）"
  echo
  echo "- generated_at: ${sign_time}"
  echo "- source_checklist_template: ${CHECKLIST_TEMPLATE}"
  echo "- gate_report: ${GATE_REPORT}"
  echo "- gate_overall_status: ${overall_status}"
  echo "- gate_done: ${done_count:-<missing>}"
  echo "- gate_open: ${open_count:-<missing>}"
  echo "- gate_blocked_actionable: ${blocked_actionable_count:-<missing>}"
  echo
  echo "## 已签署项"
  echo
  echo "- [x] **外部证据真实性签字**"
  echo "  - 负责人（Owner）：${EVIDENCE_OWNER}"
  echo "  - 签署时间：${sign_time}"
  if [[ -n "${EVIDENCE_NOTE}" ]]; then
    echo "  - 备注：${EVIDENCE_NOTE}"
  else
    echo "  - 备注：已确认公告链接、桌面端日志、下载/反馈统计来自真实生产发布批次。"
  fi
  echo
  echo "- [x] **生产环境配置冻结归档**"
  echo "  - env 文件：${PROD_ENV_FILE}"
  echo "  - sha256：${env_sha256}"
  echo "  - 冻结版本号/发布批次号：${RELEASE_VERSION}"
  echo "  - 负责人（Owner）：${RELEASE_OWNER}"
  echo "  - 签署时间：${sign_time}"
  if [[ -n "${ENV_FREEZE_NOTE}" ]]; then
    echo "  - 备注：${ENV_FREEZE_NOTE}"
  else
    echo "  - 备注：env 版本已冻结并纳入发布归档。"
  fi
  echo
  echo "## 最终发布确认"
  echo
  echo "- [x] 我确认本次 \`Backend + SDK\` 集成发布满足上线条件，同意执行生产发布。"
  echo "  - 发布负责人：${RELEASE_OWNER}"
  echo "  - 确认时间：${sign_time}"
  if [[ -n "${FINAL_NOTE}" ]]; then
    echo "  - 备注：${FINAL_NOTE}"
  fi
} > "${OUT_FILE}"

echo "Manual signoff record generated: ${OUT_FILE}"
cat "${OUT_FILE}"

