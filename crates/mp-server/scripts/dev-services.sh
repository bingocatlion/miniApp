#!/bin/bash
# 开发环境服务管理脚本
# 使用 podman 启动所需服务

set -e

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# 颜色输出
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
NC='\033[0m' # No Color

print_status() {
    echo -e "${GREEN}[✓]${NC} $1"
}

print_warning() {
    echo -e "${YELLOW}[!]${NC} $1"
}

print_error() {
    echo -e "${RED}[✗]${NC} $1"
}

# 检查 podman 是否安装
check_podman() {
    if ! command -v podman &> /dev/null; then
        print_error "podman 未安装，请先安装 podman"
        exit 1
    fi
    print_status "podman 已安装: $(podman --version)"
}

# 启动 PostgreSQL
start_postgres() {
    print_status "启动 PostgreSQL..."
    podman run -d --name uakweb-postgres \
        -e POSTGRES_USER=uakweb \
        -e POSTGRES_PASSWORD=uakweb123 \
        -e POSTGRES_DB=uakweb \
        -p 5432:5432 \
        -v uakweb-postgres-data:/var/lib/postgresql/data \
        --replace \
        postgres:16-alpine
    
    # 等待 PostgreSQL 就绪
    echo -n "等待 PostgreSQL 就绪"
    for i in {1..30}; do
        if podman exec uakweb-postgres pg_isready -U uakweb &> /dev/null; then
            echo ""
            print_status "PostgreSQL 已就绪 (localhost:5432)"
            return 0
        fi
        echo -n "."
        sleep 1
    done
    echo ""
    print_error "PostgreSQL 启动超时"
    return 1
}

# 启动 Quickwit
start_quickwit() {
    print_status "启动 Quickwit..."
    podman run -d --name uakweb-quickwit \
        -e QW_ENABLE_OTLP_ENDPOINT=true \
        -p 7280:7280 \
        -p 7281:7281 \
        -v uakweb-quickwit-data:/quickwit/qwdata \
        --replace \
        quickwit/quickwit:latest run
    
    # 等待 Quickwit 就绪
    echo -n "等待 Quickwit 就绪"
    for i in {1..60}; do
        if curl -s http://localhost:7280/health/readyz &> /dev/null; then
            echo ""
            print_status "Quickwit 已就绪 (localhost:7280)"
            return 0
        fi
        echo -n "."
        sleep 2
    done
    echo ""
    print_warning "Quickwit 可能仍在启动中，请稍后检查"
}

# 启动 ClickHouse
start_clickhouse() {
    print_status "启动 ClickHouse..."
    podman run -d --name uakweb-clickhouse \
        -e CLICKHOUSE_DB=analytics \
        -e CLICKHOUSE_USER=default \
        -e CLICKHOUSE_PASSWORD= \
        -p 8123:8123 \
        -p 9000:9000 \
        -v uakweb-clickhouse-data:/var/lib/clickhouse \
        --replace \
        clickhouse/clickhouse-server:latest
    
    # 等待 ClickHouse 就绪
    echo -n "等待 ClickHouse 就绪"
    for i in {1..30}; do
        if curl -s "http://localhost:8123/ping" &> /dev/null; then
            echo ""
            print_status "ClickHouse 已就绪 (localhost:8123)"
            return 0
        fi
        echo -n "."
        sleep 1
    done
    echo ""
    print_warning "ClickHouse 可能仍在启动中"
}

# 启动 ScyllaDB (可选)
start_scylla() {
    print_status "启动 ScyllaDB..."
    podman run -d --name uakweb-scylla \
        -p 9042:9042 \
        -v uakweb-scylla-data:/var/lib/scylla \
        --replace \
        scylladb/scylla:latest --smp 1 --memory 512M
    
    print_status "ScyllaDB 正在启动 (localhost:9042)，首次启动可能需要较长时间"
}

# 启动 MongoDB (可选)
start_mongodb() {
    print_status "启动 MongoDB..."
    podman run -d --name uakweb-mongodb \
        -e MONGO_INITDB_ROOT_USERNAME=admin \
        -e MONGO_INITDB_ROOT_PASSWORD=admin123 \
        -p 27017:27017 \
        -v uakweb-mongodb-data:/data/db \
        --replace \
        mongo:7
    
    print_status "MongoDB 已启动 (localhost:27017)"
}

# 停止所有服务
stop_all() {
    print_status "停止所有服务..."
    podman stop uakweb-postgres uakweb-quickwit uakweb-clickhouse uakweb-scylla uakweb-mongodb 2>/dev/null || true
    podman rm uakweb-postgres uakweb-quickwit uakweb-clickhouse uakweb-scylla uakweb-mongodb 2>/dev/null || true
    print_status "所有服务已停止"
}

# 查看服务状态
status() {
    echo "=== 服务状态 ==="
    echo ""
    podman ps -a --filter "name=uakweb-" --format "table {{.Names}}\t{{.Status}}\t{{.Ports}}"
}

# 查看日志
logs() {
    local service=$1
    if [ -z "$service" ]; then
        print_error "请指定服务名: postgres, quickwit, clickhouse, scylla, mongodb"
        exit 1
    fi
    podman logs -f "uakweb-$service"
}

# 显示帮助
show_help() {
    echo "使用方法: $0 <command> [options]"
    echo ""
    echo "Commands:"
    echo "  start           启动核心服务 (PostgreSQL, Quickwit, ClickHouse)"
    echo "  start-all       启动所有服务 (包括 ScyllaDB, MongoDB)"
    echo "  stop            停止所有服务"
    echo "  status          查看服务状态"
    echo "  logs <service>  查看服务日志 (postgres, quickwit, clickhouse, scylla, mongodb)"
    echo ""
    echo "单独启动服务:"
    echo "  postgres        仅启动 PostgreSQL"
    echo "  quickwit        仅启动 Quickwit"
    echo "  clickhouse      仅启动 ClickHouse"
    echo "  scylla          仅启动 ScyllaDB"
    echo "  mongodb         仅启动 MongoDB"
    echo ""
    echo "示例:"
    echo "  $0 start                # 启动核心服务"
    echo "  $0 logs postgres        # 查看 PostgreSQL 日志"
    echo "  $0 stop                 # 停止所有服务"
}

# 主逻辑
main() {
    check_podman
    
    case "${1:-}" in
        start)
            start_postgres
            start_quickwit
            start_clickhouse
            echo ""
            status
            ;;
        start-all)
            start_postgres
            start_quickwit
            start_clickhouse
            start_scylla
            start_mongodb
            echo ""
            status
            ;;
        stop)
            stop_all
            ;;
        status)
            status
            ;;
        logs)
            logs "$2"
            ;;
        postgres)
            start_postgres
            ;;
        quickwit)
            start_quickwit
            ;;
        clickhouse)
            start_clickhouse
            ;;
        scylla)
            start_scylla
            ;;
        mongodb)
            start_mongodb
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
