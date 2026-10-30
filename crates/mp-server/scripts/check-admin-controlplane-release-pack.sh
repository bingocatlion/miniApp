#!/usr/bin/env bash
set -euo pipefail

BACKEND_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

GATE_REPORT="${BACKEND_DIR}/docs/商业管理后台_上线治理门禁报告_2026-04-11.md"
MODE="preflight"
OUT_FILE=""

usage() {
  cat <<'USAGE'
Usage:
  backend/scripts/check-admin-controlplane-release-pack.sh [options]

Options:
  --gate-report <file>  Override gate report path.
  --mode <value>        Check mode: preflight | final (default: preflight).
  --out <file>          Output markdown file.
  -h, --help            Show help.
USAGE
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --gate-report)
      GATE_REPORT="$2"
      shift 2
      ;;
    --mode)
      MODE="$2"
      shift 2
      ;;
    --out)
      OUT_FILE="$2"
      shift 2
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

if [[ "${MODE}" != "preflight" && "${MODE}" != "final" ]]; then
  echo "ERROR: --mode must be preflight or final, got: ${MODE}" >&2
  exit 1
fi

if [[ -z "${OUT_FILE}" ]]; then
  if [[ "${MODE}" == "final" ]]; then
    OUT_FILE="${BACKEND_DIR}/docs/商业管理后台_上线资料完整性检查_final_$(date +%Y-%m-%d_%H%M%S).md"
  else
    OUT_FILE="${BACKEND_DIR}/docs/商业管理后台_上线资料完整性检查_$(date +%Y-%m-%d_%H%M%S).md"
  fi
fi

mkdir -p "$(dirname "${OUT_FILE}")"

required_files=(
  "${BACKEND_DIR}/docs/商业管理后台_需求与设计文档_2026-04-11.md"
  "${BACKEND_DIR}/docs/商业管理后台_能力差距矩阵_2026-04-11.md"
  "${BACKEND_DIR}/docs/任务快照_2026-04-11_商业管理后台文档规划.md"
  "${BACKEND_DIR}/docs/商业管理后台_上线治理执行手册_2026-04-11.md"
  "${BACKEND_DIR}/docs/商业管理后台_灰度发布记录_2026-04-11.md"
  "${BACKEND_DIR}/docs/商业管理后台_回滚演练记录_2026-04-11.md"
  "${BACKEND_DIR}/docs/商业管理后台_上线签署单_2026-04-11.md"
)

overall="PASS"

if [[ ! -f "${GATE_REPORT}" ]]; then
  gate_status="MISSING"
  overall="FAIL"
else
  gate_status="$(awk -F': ' '/^- overall_status: /{print $2}' "${GATE_REPORT}" | tail -n1)"
  if [[ "${gate_status}" != "PASS" ]]; then
    overall="FAIL"
  fi
fi

declare -a file_checks=()
for file in "${required_files[@]}"; do
  if [[ -f "${file}" ]]; then
    file_checks+=("PASS|${file}")
  else
    file_checks+=("FAIL|${file}")
    overall="FAIL"
  fi
done

declare -a content_checks=()
declare -a blocking_items=()

record_content_check() {
  local status="$1"
  local name="$2"
  local path="$3"
  content_checks+=("${status}|${name}|${path}")
  if [[ "${status}" != "PASS" ]]; then
    overall="FAIL"
  fi
}

record_blocking_item() {
  local message="$1"
  blocking_items+=("${message}")
}

check_not_contains_placeholder() {
  local file="$1"
  ! grep -Eq "待填写" "${file}"
}

check_release_doc_required_fields() {
  local file="$1"
  local pattern
  for pattern in \
    "^- 发布窗口：[[:space:]]*$" \
    "^- 发布负责人：[[:space:]]*$"
  do
    if grep -Eq "${pattern}" "${file}"; then
      return 1
    fi
  done
  return 0
}

check_rollback_doc_required_fields() {
  local file="$1"
  local pattern
  for pattern in \
    "^- 演练环境：[[:space:]]*$" \
    "^- 演练时间：[[:space:]]*$" \
    "^- 演练负责人：[[:space:]]*$"
  do
    if grep -Eq "${pattern}" "${file}"; then
      return 1
    fi
  done
  return 0
}

check_signoff_doc_required_fields() {
  local file="$1"
  local pattern
  for pattern in \
    "^- 当前签署状态：[[:space:]]*$" \
    "^- 发布版本/批次：[[:space:]]*$"
  do
    if grep -Eq "${pattern}" "${file}"; then
      return 1
    fi
  done
  return 0
}

check_not_contains_pending_token() {
  local file="$1"
  ! grep -Eiq "待定|待确认|待指定|待生产|待签署|Pending|pending" "${file}"
}

check_gray_release_doc_final_state() {
  local file="$1"
  grep -q "Production-Go" "${file}" || return 1
  grep -Eq "^- \[x\] 连续 30 分钟无 P1/P0 错误" "${file}" || return 1
  check_not_contains_pending_token "${file}" || return 1
  return 0
}

check_rollback_doc_final_state() {
  local file="$1"
  grep -Eq "^- \[x\] 权限未放大，菜单未越权" "${file}" || return 1
  grep -Eq "^- \[x\] 审计日志可写可查" "${file}" || return 1
  grep -Eq "^- \[x\] 关键链路恢复正常" "${file}" || return 1
  return 0
}

check_signoff_doc_final_state() {
  local file="$1"
  grep -Eq '当前签署状态：`(Production-)?Go`' "${file}" || return 1
  ! grep -Eq "\|[[:space:]]*Pending[[:space:]]*\|" "${file}" || return 1
  check_not_contains_pending_token "${file}" || return 1
  return 0
}

gray_doc="${BACKEND_DIR}/docs/商业管理后台_灰度发布记录_2026-04-11.md"
rollback_doc="${BACKEND_DIR}/docs/商业管理后台_回滚演练记录_2026-04-11.md"
signoff_doc="${BACKEND_DIR}/docs/商业管理后台_上线签署单_2026-04-11.md"

if [[ -f "${gray_doc}" ]]; then
  if check_not_contains_placeholder "${gray_doc}" && check_release_doc_required_fields "${gray_doc}"; then
    record_content_check "PASS" "gray_release_doc_content" "${gray_doc}"
  else
    record_content_check "FAIL" "gray_release_doc_content" "${gray_doc}"
    record_blocking_item "gray release doc has placeholders or missing required fields: ${gray_doc}"
  fi
fi

if [[ -f "${rollback_doc}" ]]; then
  if check_not_contains_placeholder "${rollback_doc}" && check_rollback_doc_required_fields "${rollback_doc}"; then
    record_content_check "PASS" "rollback_drill_doc_content" "${rollback_doc}"
  else
    record_content_check "FAIL" "rollback_drill_doc_content" "${rollback_doc}"
    record_blocking_item "rollback drill doc has placeholders or missing required fields: ${rollback_doc}"
  fi
fi

if [[ -f "${signoff_doc}" ]]; then
  if check_not_contains_placeholder "${signoff_doc}" && check_signoff_doc_required_fields "${signoff_doc}"; then
    record_content_check "PASS" "signoff_doc_content" "${signoff_doc}"
  else
    record_content_check "FAIL" "signoff_doc_content" "${signoff_doc}"
    record_blocking_item "signoff doc has placeholders or missing required fields: ${signoff_doc}"
  fi
fi

if [[ "${MODE}" == "final" ]]; then
  if [[ -f "${gray_doc}" ]]; then
    if check_gray_release_doc_final_state "${gray_doc}"; then
      record_content_check "PASS" "gray_release_doc_final_state" "${gray_doc}"
    else
      record_content_check "FAIL" "gray_release_doc_final_state" "${gray_doc}"
      record_blocking_item "gray release doc not ready for final signoff: ${gray_doc}"
    fi
  fi

  if [[ -f "${rollback_doc}" ]]; then
    if check_rollback_doc_final_state "${rollback_doc}"; then
      record_content_check "PASS" "rollback_drill_doc_final_state" "${rollback_doc}"
    else
      record_content_check "FAIL" "rollback_drill_doc_final_state" "${rollback_doc}"
      record_blocking_item "rollback drill doc not ready for final signoff: ${rollback_doc}"
    fi
  fi

  if [[ -f "${signoff_doc}" ]]; then
    if check_signoff_doc_final_state "${signoff_doc}"; then
      record_content_check "PASS" "signoff_doc_final_state" "${signoff_doc}"
    else
      record_content_check "FAIL" "signoff_doc_final_state" "${signoff_doc}"
      record_blocking_item "signoff doc not ready for final Go: ${signoff_doc}"
    fi
  fi
fi

{
  echo "# 商业管理后台上线资料完整性检查"
  echo
  echo "- generated_at: $(date '+%Y-%m-%d %H:%M:%S %Z')"
  echo "- mode: ${MODE}"
  echo "- overall_status: ${overall}"
  echo "- gate_report: ${GATE_REPORT}"
  echo "- gate_report_status: ${gate_status}"
  echo
  echo "## Required Artifacts"
  for item in "${file_checks[@]}"; do
    status="${item%%|*}"
    path="${item#*|}"
    echo "- ${status}: ${path}"
  done
  echo
  echo "## Artifact Content Checks"
  if [[ "${#content_checks[@]}" -eq 0 ]]; then
    echo "- WARN: no content checks executed"
  else
    for item in "${content_checks[@]}"; do
      status="${item%%|*}"
      rest="${item#*|}"
      name="${rest%%|*}"
      path="${rest#*|}"
      echo "- ${status}: ${name} => ${path}"
    done
  fi

  if [[ "${#blocking_items[@]}" -gt 0 ]]; then
    echo
    echo "## Blocking Items"
    for item in "${blocking_items[@]}"; do
      echo "- ${item}"
    done
  fi
} > "${OUT_FILE}"

echo "Admin control plane release-pack report: ${OUT_FILE}"
cat "${OUT_FILE}"

if [[ "${overall}" != "PASS" ]]; then
  exit 2
fi
