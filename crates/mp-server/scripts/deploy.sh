#!/bin/bash
#
# UakWeb Backend 部署启动脚本
# 
# 用法:
#   ./scripts/deploy.sh [command] [options]
#
# 命令:
#   dev       - 开发环境启动
#   prod      - 生产环境启动
#   build     - 仅编译
#   start     - 启动已编译的服务
#   stop      - 停止服务
#   restart   - 重启服务
#   logs      - 查看日志
#   status    - 查看服务状态
#   deps      - 启动依赖服务 (Docker)
#   deps-stop - 停止依赖服务
#   clean     - 清理构建产物
#   help      - 显示帮助
#

set -e

# ============================================================================
# 配置
# ============================================================================

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_DIR="$(dirname "$SCRIPT_DIR")"
BINARY_NAME="backend"
PID_FILE="$PROJECT_DIR/tmp/backend.pid"
LOG_DIR="$PROJECT_DIR/logs"
LOG_FILE="$LOG_DIR/backend.log"

# 默认配置
HOST="${HOST:-127.0.0.1}"
PORT="${PORT:-8080}"
LOG_LEVEL="${LOG_LEVEL:-info}"
WORKERS="${WORKERS:-}"
RUST_ENV="${RUST_ENV:-development}"

# 颜色输出
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
NC='\033[0m' # No Color

# ============================================================================
# 工具函数
# ============================================================================

log_info() {
    echo -e "${GREEN}[INFO]${NC} $1"
}

log_warn() {
    echo -e "${YELLOW}[WARN]${NC} $1"
}

log_error() {
    echo -e "${RED}[ERROR]${NC} $1"
}

log_debug() {
    if [ "$DEBUG" = "1" ]; then
        echo -e "${BLUE}[DEBUG]${NC} $1"
    fi
}

ensure_dir() {
    if [ ! -d "$1" ]; then
        mkdir -p "$1"
        log_debug "Created directory: $1"
    fi
}

# ============================================================================
# 依赖服务管理
# ============================================================================

start_deps() {
    log_info "Starting dependency services..."
    cd "$PROJECT_DIR"
    
    if [ -f "docker-compose.yml" ]; then
        docker-compose up -d
        log_info "Waiting for services to be ready..."
        sleep 5
        
        # 检查 PostgreSQL
        for i in {1..30}; do
            if docker-compose exec -T postgres pg_isready -U uakweb > /dev/null 2>&1; then
                log_info "PostgreSQL is ready"
                break
            fi
            if [ $i -eq 30 ]; then
                log_error "PostgreSQL failed to start"
                exit 1
            fi
            sleep 1
        done
    else
        log_warn "docker-compose.yml not found, skipping..."
    fi
}

stop_deps() {
    log_info "Stopping dependency services..."
    cd "$PROJECT_DIR"
    
    if [ -f "docker-compose.yml" ]; then
        docker-compose down
    fi
}

deps_status() {
    log_info "Dependency services status:"
    cd "$PROJECT_DIR"
    
    if [ -f "docker-compose.yml" ]; then
        docker-compose ps
    else
        log_warn "docker-compose.yml not found"
    fi
}

# ============================================================================
# 编译
# ============================================================================

build_dev() {
    log_info "Building in development mode..."
    cd "$PROJECT_DIR"
    cargo build
    log_info "Build complete: target/debug/$BINARY_NAME"
}

build_prod() {
    log_info "Building in release mode..."
    cd "$PROJECT_DIR"
    cargo build --release
    log_info "Build complete: target/release/$BINARY_NAME"
}

# ============================================================================
# 服务管理
# ============================================================================

get_pid() {
    if [ -f "$PID_FILE" ]; then
        local pid=$(cat "$PID_FILE")
        if ps -p "$pid" > /dev/null 2>&1; then
            echo "$pid"
            return 0
        fi
    fi
    
    # 尝试通过进程名查找
    pgrep -f "target/(debug|release)/$BINARY_NAME" 2>/dev/null | head -1
}

is_running() {
    local pid=$(get_pid)
    if [ -n "$pid" ]; then
        return 0
    fi
    return 1
}

start_service() {
    local mode="${1:-dev}"
    local binary_path
    
    if [ "$mode" = "prod" ] || [ "$mode" = "release" ]; then
        binary_path="$PROJECT_DIR/target/release/$BINARY_NAME"
        if [ ! -f "$binary_path" ]; then
            log_warn "Release binary not found, building..."
            build_prod
        fi
    else
        binary_path="$PROJECT_DIR/target/debug/$BINARY_NAME"
        if [ ! -f "$binary_path" ]; then
            log_warn "Debug binary not found, building..."
            build_dev
        fi
    fi
    
    if is_running; then
        log_warn "Backend is already running (PID: $(get_pid))"
        return 0
    fi
    
    ensure_dir "$LOG_DIR"
    ensure_dir "$(dirname "$PID_FILE")"
    
    log_info "Starting backend server..."
    log_info "  Mode: $mode"
    log_info "  Host: $HOST"
    log_info "  Port: $PORT"
    log_info "  Log Level: $LOG_LEVEL"
    
    # 设置环境变量
    export RUST_LOG="$LOG_LEVEL"
    export RUST_ENV="$RUST_ENV"
    
    # 构建启动参数
    # 注意: --log-level 是全局参数，需要在 serve 子命令之前
    local global_args="--log-level $LOG_LEVEL"
    local serve_args="serve --host $HOST --port $PORT"
    if [ -n "$WORKERS" ]; then
        serve_args="$serve_args --workers $WORKERS"
    fi
    
    # 启动服务
    if [ "$DAEMON" = "1" ] || [ "$mode" = "prod" ]; then
        # 后台运行
        nohup "$binary_path" $global_args $serve_args >> "$LOG_FILE" 2>&1 &
        local pid=$!
        echo $pid > "$PID_FILE"
        sleep 2
        
        if is_running; then
            log_info "Backend started successfully (PID: $pid)"
            log_info "Logs: $LOG_FILE"
        else
            log_error "Backend failed to start. Check logs: $LOG_FILE"
            exit 1
        fi
    else
        # 前台运行
        "$binary_path" $global_args $serve_args
    fi
}

stop_service() {
    if ! is_running; then
        log_warn "Backend is not running"
        return 0
    fi
    
    local pid=$(get_pid)
    log_info "Stopping backend (PID: $pid)..."
    
    # 发送 SIGTERM
    kill "$pid" 2>/dev/null || true
    
    # 等待进程退出
    for i in {1..30}; do
        if ! is_running; then
            log_info "Backend stopped"
            rm -f "$PID_FILE"
            return 0
        fi
        sleep 1
    done
    
    # 强制杀死
    log_warn "Force killing backend..."
    kill -9 "$pid" 2>/dev/null || true
    rm -f "$PID_FILE"
    log_info "Backend killed"
}

restart_service() {
    stop_service
    sleep 2
    start_service "$1"
}

service_status() {
    if is_running; then
        local pid=$(get_pid)
        log_info "Backend is running (PID: $pid)"
        
        # 显示资源使用
        ps -p "$pid" -o pid,ppid,%cpu,%mem,etime,command 2>/dev/null || true
        
        # 检查端口
        if lsof -i :$PORT > /dev/null 2>&1; then
            log_info "Listening on port $PORT"
        fi
    else
        log_info "Backend is not running"
    fi
}

view_logs() {
    local lines="${1:-100}"
    
    if [ -f "$LOG_FILE" ]; then
        tail -n "$lines" -f "$LOG_FILE"
    else
        log_warn "Log file not found: $LOG_FILE"
        
        # 尝试查看控制台日志
        if [ -d "$LOG_DIR" ]; then
            local latest=$(ls -t "$LOG_DIR"/*.log 2>/dev/null | head -1)
            if [ -n "$latest" ]; then
                log_info "Showing: $latest"
                tail -n "$lines" -f "$latest"
            fi
        fi
    fi
}

# ============================================================================
# 清理
# ============================================================================

clean() {
    log_info "Cleaning build artifacts..."
    cd "$PROJECT_DIR"
    cargo clean
    rm -rf tmp/
    log_info "Clean complete"
}

# ============================================================================
# 数据库迁移
# ============================================================================

run_migrations() {
    log_info "Running database migrations..."
    cd "$PROJECT_DIR"
    
    if command -v diesel > /dev/null 2>&1; then
        diesel migration run
        log_info "Migrations complete"
    else
        log_warn "diesel CLI not found. Install with: cargo install diesel_cli"
    fi
}

# ============================================================================
# 健康检查
# ============================================================================

health_check() {
    local url="http://$HOST:$PORT/api/v1/health"
    
    log_info "Checking health: $url"
    
    if curl -s -f "$url" > /dev/null 2>&1; then
        log_info "Health check passed"
        return 0
    else
        # 尝试登录接口
        local login_url="http://$HOST:$PORT/api/v1/auth/login"
        if curl -s -X POST "$login_url" -H "Content-Type: application/json" -d '{}' > /dev/null 2>&1; then
            log_info "Server is responding"
            return 0
        fi
        log_error "Health check failed"
        return 1
    fi
}

# ============================================================================
# 帮助
# ============================================================================

show_help() {
    cat << EOF
UakWeb Backend 部署脚本

用法: $0 [command] [options]

命令:
  dev             开发环境启动 (前台运行)
  prod            生产环境启动 (后台运行)
  build           编译 (开发模式)
  build-prod      编译 (生产模式)
  start           启动服务 (后台)
  stop            停止服务
  restart         重启服务
  status          查看服务状态
  logs [n]        查看日志 (最后 n 行，默认 100)
  deps            启动依赖服务 (Docker)
  deps-stop       停止依赖服务
  deps-status     查看依赖服务状态
  migrate         运行数据库迁移
  health          健康检查
  clean           清理构建产物
  help            显示帮助

环境变量:
  HOST            监听地址 (默认: 127.0.0.1)
  PORT            监听端口 (默认: 8080)
  LOG_LEVEL       日志级别 (默认: info)
  WORKERS         工作线程数 (默认: CPU 核心数)
  RUST_ENV        运行环境 (development/production)
  DAEMON          后台运行 (1=是)
  DEBUG           调试模式 (1=是)

示例:
  $0 dev                          # 开发模式启动
  $0 prod                         # 生产模式启动
  PORT=3000 $0 start              # 在端口 3000 启动
  LOG_LEVEL=debug $0 dev          # 调试日志级别
  $0 deps && $0 migrate && $0 dev # 完整开发流程

EOF
}

# ============================================================================
# 主入口
# ============================================================================

main() {
    local command="${1:-help}"
    shift || true
    
    case "$command" in
        dev)
            RUST_ENV="development"
            start_service "dev"
            ;;
        prod)
            RUST_ENV="production"
            DAEMON=1 start_service "prod"
            ;;
        build)
            build_dev
            ;;
        build-prod)
            build_prod
            ;;
        start)
            DAEMON=1 start_service "${1:-dev}"
            ;;
        stop)
            stop_service
            ;;
        restart)
            restart_service "${1:-dev}"
            ;;
        status)
            service_status
            ;;
        logs)
            view_logs "${1:-100}"
            ;;
        deps)
            start_deps
            ;;
        deps-stop)
            stop_deps
            ;;
        deps-status)
            deps_status
            ;;
        migrate)
            run_migrations
            ;;
        health)
            health_check
            ;;
        clean)
            clean
            ;;
        help|--help|-h)
            show_help
            ;;
        *)
            log_error "Unknown command: $command"
            show_help
            exit 1
            ;;
    esac
}

# 切换到项目目录
cd "$PROJECT_DIR"

# 执行主函数
main "$@"
