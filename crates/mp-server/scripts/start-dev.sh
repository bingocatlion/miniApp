#!/bin/bash
#
# 快速启动开发环境
# 包含: 依赖服务 + 数据库迁移 + 后端服务
#

set -e

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DEPLOY_SCRIPT="$SCRIPT_DIR/deploy.sh"

echo "=========================================="
echo "  UakWeb Backend - 开发环境快速启动"
echo "=========================================="
echo ""

# 1. 启动依赖服务
echo ">>> 步骤 1/3: 启动依赖服务 (Docker)..."
$DEPLOY_SCRIPT deps

# 2. 运行数据库迁移
echo ""
echo ">>> 步骤 2/3: 运行数据库迁移..."
$DEPLOY_SCRIPT migrate 2>/dev/null || echo "  [跳过] diesel CLI 未安装"

# 3. 启动后端服务
echo ""
echo ">>> 步骤 3/3: 启动后端服务..."
$DEPLOY_SCRIPT dev
