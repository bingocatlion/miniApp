#!/bin/bash
# ============================================================================
# Quickwit 初始化脚本
# UakWeb Backend Audit Log Index
# ============================================================================
# 使用方法:
#   chmod +x init_quickwit.sh
#   ./init_quickwit.sh
# ============================================================================

set -e

# 配置
QUICKWIT_URL="${QUICKWIT_URL:-http://localhost:7280}"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
INDEX_CONFIG="$SCRIPT_DIR/quickwit/audit-logs-index.json"

# 颜色输出
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
RED='\033[0;31m'
NC='\033[0m'

print_status() {
    echo -e "${GREEN}[✓]${NC} $1"
}

print_warning() {
    echo -e "${YELLOW}[!]${NC} $1"
}

print_error() {
    echo -e "${RED}[✗]${NC} $1"
}

# 检查 Quickwit 是否可用
check_quickwit() {
    print_status "检查 Quickwit 服务..."
    
    if ! curl -s "${QUICKWIT_URL}/health/readyz" > /dev/null 2>&1; then
        print_error "无法连接到 Quickwit: ${QUICKWIT_URL}"
        echo "请确保 Quickwit 服务正在运行"
        exit 1
    fi
    
    print_status "Quickwit 服务正常"
}

# 检查索引是否存在
index_exists() {
    local index_id=$1
    local response=$(curl -s -o /dev/null -w "%{http_code}" "${QUICKWIT_URL}/api/v1/indexes/${index_id}")
    [ "$response" = "200" ]
}

# 创建索引
create_index() {
    local index_id="audit-logs"
    
    if index_exists "$index_id"; then
        print_warning "索引 '${index_id}' 已存在"
        read -p "是否删除并重新创建? (yes/no): " confirm
        if [ "$confirm" = "yes" ]; then
            delete_index "$index_id"
        else
            echo "跳过索引创建"
            return
        fi
    fi
    
    print_status "创建审计日志索引..."
    
    if [ ! -f "$INDEX_CONFIG" ]; then
        print_error "索引配置文件不存在: $INDEX_CONFIG"
        exit 1
    fi
    
    response=$(curl -s -X POST "${QUICKWIT_URL}/api/v1/indexes" \
        -H "Content-Type: application/json" \
        -d @"$INDEX_CONFIG")
    
    if echo "$response" | grep -q '"index_id"'; then
        print_status "索引创建成功"
    else
        print_error "索引创建失败: $response"
        exit 1
    fi
}

# 删除索引
delete_index() {
    local index_id=$1
    print_warning "删除索引: ${index_id}"
    
    curl -s -X DELETE "${QUICKWIT_URL}/api/v1/indexes/${index_id}" > /dev/null
    
    print_status "索引已删除"
}

# 获取索引信息
get_index_info() {
    local index_id="audit-logs"
    
    if ! index_exists "$index_id"; then
        print_error "索引不存在: ${index_id}"
        return 1
    fi
    
    print_status "获取索引信息..."
    echo ""
    curl -s "${QUICKWIT_URL}/api/v1/indexes/${index_id}" | python3 -m json.tool 2>/dev/null || \
        curl -s "${QUICKWIT_URL}/api/v1/indexes/${index_id}"
}

# 获取索引统计
get_index_stats() {
    local index_id="audit-logs"
    
    if ! index_exists "$index_id"; then
        print_error "索引不存在: ${index_id}"
        return 1
    fi
    
    print_status "获取索引统计..."
    echo ""
    curl -s "${QUICKWIT_URL}/api/v1/indexes/${index_id}/describe" | python3 -m json.tool 2>/dev/null || \
        curl -s "${QUICKWIT_URL}/api/v1/indexes/${index_id}/describe"
}

# 插入测试数据
insert_test_data() {
    local index_id="audit-logs"
    
    if ! index_exists "$index_id"; then
        print_error "索引不存在，请先创建索引"
        return 1
    fi
    
    print_status "插入测试数据..."
    
    # 生成当前时间
    local timestamp=$(date -u +"%Y-%m-%dT%H:%M:%SZ")
    
    # 测试日志数据
    local test_data=$(cat <<EOF
{"id":"test-001","timestamp":"${timestamp}","level":"info","user_id":"admin","tenant_id":"default","action":"login","resource_type":"user","resource_id":"admin","ip_address":"127.0.0.1","user_agent":"Mozilla/5.0","request_method":"POST","request_path":"/api/auth/login","response_status":200,"response_time_ms":150,"success":true}
{"id":"test-002","timestamp":"${timestamp}","level":"info","user_id":"admin","tenant_id":"default","action":"read","resource_type":"menu","resource_id":"1","ip_address":"127.0.0.1","user_agent":"Mozilla/5.0","request_method":"GET","request_path":"/api/menu/list","response_status":200,"response_time_ms":50,"success":true}
{"id":"test-003","timestamp":"${timestamp}","level":"warn","user_id":"unknown","tenant_id":"default","action":"login_failed","resource_type":"user","resource_id":"unknown","ip_address":"192.168.1.100","user_agent":"Mozilla/5.0","request_method":"POST","request_path":"/api/auth/login","response_status":401,"response_time_ms":30,"success":false,"error_message":"Invalid credentials"}
EOF
)
    
    response=$(echo "$test_data" | curl -s -X POST "${QUICKWIT_URL}/api/v1/${index_id}/ingest" \
        -H "Content-Type: application/x-ndjson" \
        --data-binary @-)
    
    if echo "$response" | grep -q '"num_docs_for_processing"'; then
        print_status "测试数据插入成功"
        echo "$response" | python3 -m json.tool 2>/dev/null || echo "$response"
    else
        print_error "测试数据插入失败: $response"
    fi
}

# 搜索测试
search_test() {
    local index_id="audit-logs"
    
    if ! index_exists "$index_id"; then
        print_error "索引不存在"
        return 1
    fi
    
    print_status "执行搜索测试..."
    echo ""
    
    # 搜索所有日志
    echo "=== 搜索所有日志 ==="
    curl -s "${QUICKWIT_URL}/api/v1/${index_id}/search?query=*" | python3 -m json.tool 2>/dev/null || \
        curl -s "${QUICKWIT_URL}/api/v1/${index_id}/search?query=*"
    
    echo ""
    echo "=== 搜索登录失败 ==="
    curl -s "${QUICKWIT_URL}/api/v1/${index_id}/search?query=action:login_failed" | python3 -m json.tool 2>/dev/null || \
        curl -s "${QUICKWIT_URL}/api/v1/${index_id}/search?query=action:login_failed"
}

# 显示帮助
show_help() {
    echo "Quickwit 审计日志索引管理脚本"
    echo ""
    echo "使用方法: $0 <command>"
    echo ""
    echo "Commands:"
    echo "  create      创建审计日志索引"
    echo "  delete      删除审计日志索引"
    echo "  info        获取索引信息"
    echo "  stats       获取索引统计"
    echo "  test-data   插入测试数据"
    echo "  search      执行搜索测试"
    echo "  help        显示帮助"
    echo ""
    echo "环境变量:"
    echo "  QUICKWIT_URL  Quickwit 服务地址 (默认: http://localhost:7280)"
}

# 主逻辑
main() {
    case "${1:-create}" in
        create)
            check_quickwit
            create_index
            ;;
        delete)
            check_quickwit
            delete_index "audit-logs"
            ;;
        info)
            check_quickwit
            get_index_info
            ;;
        stats)
            check_quickwit
            get_index_stats
            ;;
        test-data)
            check_quickwit
            insert_test_data
            ;;
        search)
            check_quickwit
            search_test
            ;;
        help|--help|-h)
            show_help
            ;;
        *)
            show_help
            exit 1
            ;;
    esac
}

main "$@"
