#!/bin/bash
#
# 生产环境部署脚本
# 包含: 编译 + 数据库迁移 + 服务启动
#

set -e

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DEPLOY_SCRIPT="$SCRIPT_DIR/deploy.sh"

echo "=========================================="
echo "  UakWeb Backend - 生产环境部署"
echo "=========================================="
echo ""

# 确认
read -p "确认部署到生产环境? (y/N): " confirm
if [ "$confirm" != "y" ] && [ "$confirm" != "Y" ]; then
    echo "已取消"
    exit 0
fi

# 1. 停止现有服务
echo ""
echo ">>> 步骤 1/4: 停止现有服务..."
$DEPLOY_SCRIPT stop 2>/dev/null || true

# 2. 编译生产版本
echo ""
echo ">>> 步骤 2/4: 编译生产版本..."
$DEPLOY_SCRIPT build-prod

# 3. 运行数据库迁移
echo ""
echo ">>> 步骤 3/4: 运行数据库迁移..."
$DEPLOY_SCRIPT migrate 2>/dev/null || echo "  [跳过] diesel CLI 未安装或迁移失败"

# 4. 启动生产服务
echo ""
echo ">>> 步骤 4/4: 启动生产服务..."
$DEPLOY_SCRIPT prod

# 5. 健康检查
echo ""
echo ">>> 等待服务就绪..."
sleep 3
$DEPLOY_SCRIPT health

echo ""
echo "=========================================="
echo "  部署完成!"
echo "=========================================="
$DEPLOY_SCRIPT status
