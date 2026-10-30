#!/usr/bin/env bash
set -uo pipefail

BACKEND_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORKSPACE_DIR="$(dirname "${BACKEND_DIR}")"
FRONTEND_DIR="${WORKSPACE_DIR}/frontend/vue-vben-admin"

OUT_FILE=""
WITH_MYSQL_RUNTIME=0

usage() {
  cat <<'EOF'
Usage:
  backend/scripts/run-admin-controlplane-gates.sh [--out <file>] [--with-mysql-runtime]

Options:
  --out <file>            Output markdown report file.
  --with-mysql-runtime    Start a temporary Docker MySQL and run init/CRUD checks.
  -h, --help              Show help.
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --out)
      OUT_FILE="$2"
      shift 2
      ;;
    --with-mysql-runtime)
      WITH_MYSQL_RUNTIME=1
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

if [[ -z "${OUT_FILE}" ]]; then
  OUT_FILE="${BACKEND_DIR}/docs/商业管理后台_上线治理门禁报告_$(date +%Y-%m-%d_%H%M%S).md"
fi

mkdir -p "$(dirname "${OUT_FILE}")"

declare -a STEP_IDS=()
declare -a STEP_NAMES=()
declare -a STEP_STATUSES=()
declare -a STEP_LOGS=()

run_step() {
  local step_id="$1"
  local step_name="$2"
  shift 2
  local step_log="/tmp/admin_controlplane_gate_${step_id}_$(date +%Y-%m-%d_%H%M%S).log"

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

check_required_admin_menu_paths() {
  # Admin feature menu seeds moved to a data file (Phase 2 refactor).
  local file="${BACKEND_DIR}/src/api/menu/admin_feature_menu_seeds.json"
  local missing=0
  local path
  for path in \
    "/system/billing" \
    "/system/tenants" \
    "/admin/operations/debug"
  do
    if ! grep -qF "${path}" "${file}"; then
      echo "missing admin menu path seed: ${path}"
      missing=1
    fi
  done
  [[ "${missing}" -eq 0 ]]
}

check_required_access_mappings() {
  local file="${FRONTEND_DIR}/apps/web-ele/src/utils/admin-access.ts"
  local missing=0
  local resource
  for resource in \
    "/api/v1/admin/reports/export" \
    "/api/v1/admin/audits" \
    "/api/v1/admin/audits/**" \
    "/api/v1/domains" \
    "/api/v1/domains/**" \
    "/api/v1/permissions/resources"
  do
    if ! grep -qF "${resource}" "${file}"; then
      echo "missing admin access mapping: ${resource}"
      missing=1
    fi
  done
  [[ "${missing}" -eq 0 ]]
}

check_operations_features() {
  local file="${FRONTEND_DIR}/apps/web-ele/src/views/admin/operations/index.vue"
  local missing=0
  local marker
  for marker in \
    "导出CSV" \
    "操作回放（审计）" \
    "exportAdminReportsCsv" \
    "listAdminAudits"
  do
    if ! grep -qF "${marker}" "${file}"; then
      echo "missing operations capability marker: ${marker}"
      missing=1
    fi
  done
  [[ "${missing}" -eq 0 ]]
}

check_permissions_bulk_authoring() {
  local file="${FRONTEND_DIR}/apps/web-ele/src/views/system/permissions/policies.vue"
  local missing=0
  local marker
  for marker in \
    "policyTemplateOptions" \
    "handleBatchAddPolicies" \
    "批量添加策略" \
    "批量 Object（每行一个或逗号分隔）"
  do
    if ! grep -qF "${marker}" "${file}"; then
      echo "missing permissions bulk-authoring marker: ${marker}"
      missing=1
    fi
  done
  [[ "${missing}" -eq 0 ]]
}

check_release_pack_preflight() {
  local report_file="/tmp/admin_controlplane_release_pack_preflight_$(date +%Y-%m-%d_%H%M%S).md"
  bash "${BACKEND_DIR}/scripts/check-admin-controlplane-release-pack.sh" \
    --mode preflight \
    --gate-report "${BACKEND_DIR}/docs/商业管理后台_上线治理门禁报告_2026-04-11.md" \
    --out "${report_file}"
}

contains_pending_tokens() {
  local file="$1"
  grep -Eiq "待定|待确认|待指定|待生产|待签署|Pending|pending|Preflight" "${file}"
}

check_release_window_confirmed() {
  local gray_doc="${BACKEND_DIR}/docs/商业管理后台_灰度发布记录_2026-04-11.md"
  [[ -f "${gray_doc}" ]] || return 1
  grep -q '当前状态：`Production-Go`' "${gray_doc}" || return 1
  grep -Eq "^- \\[x\\] 连续 30 分钟无 P1/P0 错误" "${gray_doc}" || return 1
  contains_pending_tokens "${gray_doc}" && return 1
  return 0
}

check_monitoring_oncall_confirmed() {
  local signoff_doc="${BACKEND_DIR}/docs/商业管理后台_上线签署单_2026-04-11.md"
  [[ -f "${signoff_doc}" ]] || return 1
  grep -Eq "^- 值守联系人：[[:space:]]*[^[:space:]].*$" "${signoff_doc}" || return 1
  grep -Eq "^- 应急联系人：[[:space:]]*[^[:space:]].*$" "${signoff_doc}" || return 1
  contains_pending_tokens "${signoff_doc}" && return 1
  return 0
}

check_rollback_archived() {
  local rollback_doc="${BACKEND_DIR}/docs/商业管理后台_回滚演练记录_2026-04-11.md"
  [[ -f "${rollback_doc}" ]] || return 1
  grep -Eq "^- \\[x\\] 权限未放大，菜单未越权" "${rollback_doc}" || return 1
  grep -Eq "^- \\[x\\] 审计日志可写可查" "${rollback_doc}" || return 1
  grep -Eq "^- \\[x\\] 关键链路恢复正常" "${rollback_doc}" || return 1
  return 0
}

check_signoff_snapshot_synced() {
  local signoff_doc="${BACKEND_DIR}/docs/商业管理后台_上线签署单_2026-04-11.md"
  local final_doc="${BACKEND_DIR}/docs/商业管理后台_最终签署就绪检查_2026-04-11.md"
  local snapshot_doc="${BACKEND_DIR}/docs/任务快照_2026-04-11_商业管理后台文档规划.md"
  [[ -f "${signoff_doc}" && -f "${final_doc}" && -f "${snapshot_doc}" ]] || return 1
  grep -q '当前签署状态：`Go`' "${signoff_doc}" || return 1
  grep -q "overall_status: PASS" "${final_doc}" || return 1
  grep -q '上线签署单状态：`Go`' "${snapshot_doc}" || return 1
  return 0
}

run_step "G1" "backend casbin service regression tests" \
  bash -lc "cd '${BACKEND_DIR}' && cargo test services::casbin::tests:: --lib -- --nocapture"

run_step "G2" "backend permission resource coverage tests" \
  bash -lc "cd '${BACKEND_DIR}' && cargo test api::casbin::tests:: --lib -- --nocapture"

run_step "G3" "backend reports export csv tests" \
  bash -lc "cd '${BACKEND_DIR}' && cargo test csv_escape_field_handles_quotes_and_new_lines --lib -- --nocapture && cargo test build_admin_reports_csv_contains_header_and_rows --lib -- --nocapture"

run_step "G4" "frontend typecheck for admin control plane" \
  bash -lc "cd '${FRONTEND_DIR}' && pnpm -F @vben/web-ele run typecheck"

run_step "G5" "admin menu seed coverage check" \
  check_required_admin_menu_paths

run_step "G6" "admin access mapping coverage check" \
  check_required_access_mappings

run_step "G7" "operations export and replay capability check" \
  check_operations_features

run_step "G8" "permissions template and batch authorize capability check" \
  check_permissions_bulk_authoring

run_step "G9" "admin release-pack preflight check" \
  check_release_pack_preflight

run_step "G10" "admin init schema drift check" \
  bash "${BACKEND_DIR}/scripts/check-admin-init-schema-drift.sh"

# G11 admin MySQL runtime check removed in migration S2 (PostgreSQL only).

overall_status="PASS"
for idx in "${!STEP_IDS[@]}"; do
  if [[ "${STEP_STATUSES[$idx]}" != "PASS" ]]; then
    overall_status="FAIL"
  fi
done

release_window_mark="[ ]"
monitoring_oncall_mark="[ ]"
rollback_archived_mark="[ ]"
signoff_snapshot_mark="[ ]"

if check_release_window_confirmed; then
  release_window_mark="[x]"
fi
if check_monitoring_oncall_confirmed; then
  monitoring_oncall_mark="[x]"
fi
if check_rollback_archived; then
  rollback_archived_mark="[x]"
fi
if check_signoff_snapshot_synced; then
  signoff_snapshot_mark="[x]"
fi

{
  echo "# 商业管理后台上线治理门禁报告"
  echo
  echo "- generated_at: $(date '+%Y-%m-%d %H:%M:%S %Z')"
  echo "- overall_status: ${overall_status}"
  echo "- backend_dir: ${BACKEND_DIR}"
  echo "- frontend_dir: ${FRONTEND_DIR}"
  echo "- with_mysql_runtime: ${WITH_MYSQL_RUNTIME}"
  echo
  echo "## Gate Results"
  for idx in "${!STEP_IDS[@]}"; do
    echo "- ${STEP_IDS[$idx]}: ${STEP_NAMES[$idx]} => ${STEP_STATUSES[$idx]}"
    echo "  log: ${STEP_LOGS[$idx]}"
  done
  echo
  echo "## Release Checklist (M4)"
  echo "- ${release_window_mark} 灰度发布批次与窗口确认"
  echo "- ${monitoring_oncall_mark} 监控告警阈值与值守人确认"
  echo "- ${rollback_archived_mark} 回滚预案演练记录归档"
  echo "- ${signoff_snapshot_mark} 上线签署与任务快照同步"
} > "${OUT_FILE}"

echo "Admin control plane gate report: ${OUT_FILE}"
cat "${OUT_FILE}"

if [[ "${overall_status}" != "PASS" ]]; then
  exit 2
fi
