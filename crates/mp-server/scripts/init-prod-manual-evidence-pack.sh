#!/usr/bin/env bash
set -euo pipefail

BACKEND_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RELEASE_ID=""
OUT_DIR=""
FORCE=false

usage() {
  cat <<'EOF'
Usage:
  backend/scripts/init-prod-manual-evidence-pack.sh \
    --release-id <value> \
    [--out-dir <dir>] \
    [--force]

Options:
  --release-id <value>   Required. Release identifier (e.g. backend-rc-2026-04-11-a)
  --out-dir <dir>        Optional. Output directory (default: backend/docs/evidence/prod/<release-id>)
  --force                Overwrite existing template files
  -h, --help             Show help
EOF
}

write_file() {
  local target="$1"
  local content="$2"

  if [[ -f "${target}" && "${FORCE}" != "true" ]]; then
    echo "skip existing: ${target}"
    return 0
  fi

  cat > "${target}" <<EOF
${content}
EOF
  echo "write: ${target}"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --release-id)
      RELEASE_ID="$2"
      shift 2
      ;;
    --out-dir)
      OUT_DIR="$2"
      shift 2
      ;;
    --force)
      FORCE=true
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

if [[ -z "${RELEASE_ID}" ]]; then
  echo "ERROR: --release-id is required" >&2
  usage >&2
  exit 1
fi

if [[ -z "${OUT_DIR}" ]]; then
  OUT_DIR="${BACKEND_DIR}/docs/evidence/prod/${RELEASE_ID}"
fi

mkdir -p "${OUT_DIR}"

readme_content="# 目标环境人工门禁执行包（${RELEASE_ID}）

## 使用说明

1. 先完成自动化门禁（S1-S6）并确认 overall_status=PASS。
2. 再按本目录模板逐项补齐 Phase2/3/4 人工与目标环境证据。
3. 所有项完成后，执行 finalize-prod-signoff-record.sh 生成正式签署记录。

## 文件清单

- phase2_cluster.md：Phase2 集群与容灾 5 项
- phase3_commercial_ops.md：Phase3 商业化与运维 5 项
- phase4_rollback_release.md：Phase4 回滚与发布控制 4 项
- final_manual_signoff.md：最终人工签署信息汇总

## 与签署门禁报告对应关系

- Phase2 对应：3 节点联测、failover、限流一致性、shard expansion、migration 回退
- Phase3 对应：billing webhook、quickwit、otel、push 凭据、24h 观测基线
- Phase4 对应：功能回滚、版本回滚、上线窗口联系人、上线后值守
"

phase2_content="# Phase2 集群上线收口（${RELEASE_ID}）

- [ ] 3 节点 + Redis registry 联测通过
  - 执行记录：
  - 证据路径：
  - 负责人：
- [ ] failover 闭环演练通过（含 RTO/RPO）
  - 演练步骤：
  - RTO/RPO：
  - 证据路径：
  - 负责人：
- [ ] Redis 限流一致性验证通过
  - 验证方法：
  - 证据路径：
  - 负责人：
- [ ] shard expansion staging 演练通过
  - 变更窗口：
  - 证据路径：
  - 负责人：
- [ ] migration 预演与回退验证通过
  - 回退点说明：
  - 证据路径：
  - 负责人：
"

phase3_content="# Phase3 商业化与运维收口（${RELEASE_ID}）

- [ ] Billing webhook（签名/幂等/降级）验收通过
  - 验证命令与结果：
  - 证据路径：
  - 负责人：
- [ ] Quickwit 写查与故障注入验收通过
  - 验证场景：
  - 证据路径：
  - 负责人：
- [ ] OTEL -> collector -> Grafana 联调通过
  - 仪表盘链接：
  - 证据路径：
  - 负责人：
- [ ] FCM/APNS 生产凭据验收通过
  - 凭据版本与生效时间：
  - 证据路径：
  - 负责人：
- [ ] 发布后 24h 观测基线已制定
  - 基线指标：
  - 证据路径：
  - 负责人：
"

phase4_content="# Phase4 回滚与发布控制（${RELEASE_ID}）

- [ ] 功能级回滚演练记录完成
  - 演练命令：
  - 证据路径：
  - 负责人：
- [ ] 版本级回滚演练记录完成
  - 回滚版本：
  - 证据路径：
  - 负责人：
- [ ] 上线窗口与应急联系人确认
  - 窗口时间：
  - 联系人列表：
  - 证据路径：
- [ ] 上线后值守安排完成
  - 值守排班：
  - 升级路径：
  - 证据路径：
"

signoff_content="# 最终人工签署汇总（${RELEASE_ID}）

## 输入参数

- PROD_ENV_FILE:
- RELEASE_VERSION:
- EVIDENCE_OWNER:
- RELEASE_OWNER:

## 正式签署命令

cd /Volumes/KIOXIA/UakWeb/backend
bash ./scripts/finalize-prod-signoff-record.sh \
  --prod-env <PROD_ENV_FILE> \
  --gate-report ./docs/生产上线签署门禁报告_latest.md \
  --release-version <RELEASE_VERSION> \
  --evidence-owner <EVIDENCE_OWNER> \
  --release-owner <RELEASE_OWNER> \
  --confirm-real-evidence \
  --confirm-release-ready \
  --out ./docs/生产上线人工签署记录_${RELEASE_ID}_正式版.md

## 签署状态

- [ ] 外部证据真实性签字
- [ ] 生产环境配置冻结归档
- [ ] 最终发布确认
"

write_file "${OUT_DIR}/README.md" "${readme_content}"
write_file "${OUT_DIR}/phase2_cluster.md" "${phase2_content}"
write_file "${OUT_DIR}/phase3_commercial_ops.md" "${phase3_content}"
write_file "${OUT_DIR}/phase4_rollback_release.md" "${phase4_content}"
write_file "${OUT_DIR}/final_manual_signoff.md" "${signoff_content}"

echo "evidence pack ready: ${OUT_DIR}"
