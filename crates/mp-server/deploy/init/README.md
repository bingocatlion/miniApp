# UakWeb Backend 数据库初始化脚本

本目录包含 UakWeb 后端系统支持的所有数据库的初始化脚本。

## 目录结构

```
deploy/init/
├── README.md                    # 本文档
├── init_postgres.sql            # PostgreSQL 初始化脚本
├── init_mysql.sql               # MySQL 初始化脚本
├── init_sqlite.sql              # SQLite 初始化脚本
├── init_scylla.cql              # ScyllaDB/Cassandra 初始化脚本
├── init_mongodb.js              # MongoDB 初始化脚本
├── init_foundationdb.sh         # FoundationDB 初始化脚本
├── init_clickhouse.sql          # ClickHouse 分析数据库初始化脚本
├── init_duckdb.sql              # DuckDB 分析数据库初始化脚本
├── init_quickwit.sh             # Quickwit 审计日志索引初始化脚本
└── quickwit/
    └── audit-logs-index.json    # Quickwit 索引配置
```

## 主数据库初始化

### PostgreSQL (推荐生产环境)

```bash
# 方法1: 使用 psql
psql -h localhost -U postgres -d uakweb -f init_postgres.sql

# 方法2: 使用 Docker
docker exec -i postgres psql -U postgres -d uakweb < init_postgres.sql
```

**包含内容:**
- 所有业务表 (tenants, users, routers, casbin_rule, messages, message_deliveries)
- 索引和外键约束
- 默认数据 (租户、管理员用户、菜单、Casbin 规则)

### MySQL

```bash
# 方法1: 使用 mysql 客户端
mysql -h localhost -u root -p uakweb < init_mysql.sql

# 方法2: 使用 Docker
docker exec -i mysql mysql -u root -p uakweb < init_mysql.sql
```

**包含内容:**
- UTF8MB4 字符集的数据库和表
- 所有业务表 (InnoDB 引擎)
- 外键约束、索引
- 视图和存储过程
- 默认数据

### SQLite (开发/嵌入式环境)

```bash
# 方法1: 创建新数据库
sqlite3 uakweb.db < init_sqlite.sql

# 方法2: 在 SQLite 中执行
sqlite3 uakweb.db
.read init_sqlite.sql
```

**包含内容:**
- WAL 模式启用 (提高并发性能)
- 所有业务表
- 自动更新 updated_at 的触发器
- 视图
- 默认数据

### ScyllaDB / Cassandra

```bash
# 方法1: 使用 cqlsh
cqlsh -f init_scylla.cql

# 方法2: 使用 Docker
docker exec -i scylla cqlsh < init_scylla.cql
```

**包含内容:**
- Keyspace 创建
- 所有业务表
- 物化视图 (用于不同查询模式)
- 计数器表 (用于 ID 生成)
- 默认数据

### MongoDB

```bash
# 方法1: 使用 mongosh
mongosh < init_mongodb.js

# 方法2: 使用 Docker
docker exec -i mongo mongosh < init_mongodb.js

# 方法3: 指定数据库
mongosh mongodb://localhost:27017/uakweb init_mongodb.js
```

**包含内容:**
- 集合创建 (带 JSON Schema 验证器)
- 索引 (包括唯一索引和复合索引)
- 计数器集合 (用于自增 ID)
- 默认数据

### FoundationDB

```bash
# 添加执行权限
chmod +x init_foundationdb.sh

# 初始化数据
./init_foundationdb.sh init

# 验证数据
./init_foundationdb.sh verify

# 清空数据 (危险!)
./init_foundationdb.sh clear
```

**包含内容:**
- 租户数据
- 管理员用户
- 默认菜单
- Casbin 规则
- 二级索引键

## 分析数据库初始化

### ClickHouse

```bash
# 方法1: 使用 clickhouse-client
clickhouse-client --multiquery < init_clickhouse.sql

# 方法2: 使用 Docker
docker exec -i clickhouse clickhouse-client --multiquery < init_clickhouse.sql
```

**包含内容:**
- 用户事件表 (主事件存储)
- 日活/月活统计表 (物化视图自动聚合)
- 页面访问统计
- 登录统计
- 错误统计
- API 性能统计
- 用户漏斗和留存分析表

### DuckDB (嵌入式分析)

```bash
# 方法1: 使用 duckdb CLI
duckdb uakweb_analytics.duckdb < init_duckdb.sql

# 方法2: 在 DuckDB 中执行
duckdb uakweb_analytics.duckdb
.read init_duckdb.sql
```

**包含内容:**
- 用户事件表
- 日活/月活统计表
- 页面访问、登录、错误、API性能统计
- 用户留存和会话分析表
- 聚合视图 (实时统计)
- 支持 Parquet 文件导入/导出

## 审计日志初始化

### Quickwit

```bash
# 添加执行权限
chmod +x init_quickwit.sh

# 创建索引
./init_quickwit.sh create

# 查看索引信息
./init_quickwit.sh info

# 获取索引统计
./init_quickwit.sh stats

# 插入测试数据
./init_quickwit.sh test-data

# 执行搜索测试
./init_quickwit.sh search

# 删除索引
./init_quickwit.sh delete
```

**环境变量:**
```bash
export QUICKWIT_URL=http://localhost:7280
```

**索引字段:**
- `id` - 日志唯一标识
- `timestamp` - 时间戳
- `level` - 日志级别 (info, warn, error)
- `user_id`, `tenant_id` - 用户和租户标识
- `action` - 操作类型 (login, create, update, delete 等)
- `resource_type`, `resource_id` - 资源类型和标识
- `ip_address`, `user_agent` - 客户端信息
- `request_*`, `response_*` - 请求/响应信息
- `success`, `error_message` - 执行结果
- `old_value`, `new_value` - 变更记录

## 默认数据说明

所有初始化脚本都包含以下默认数据:

### 默认租户
- ID: `00000000-0000-0000-0000-000000000001`
- 名称: 默认租户
- 域名: default

### 默认管理员
- 用户名: admin
- 邮箱: admin@example.com
- **注意:** 密码为占位符，首次登录需要重置

### 默认菜单
1. Dashboard (仪表盘)
   - Analysis (分析页)
2. System (系统管理)

### 默认 Casbin 规则
- admin 角色拥有所有权限
- admin 用户属于 admin 角色

## 注意事项

1. **幂等性**: 在空库或已完成清库后，所有脚本都可重复执行，不会产生重复默认数据

2. **破坏性 schema 变更**: 像“用户业务 ID 从 UUID 切换到 i64”这类变更，不能依赖重复执行初始化脚本覆盖旧表结构。必须先执行清库/重建，再执行对应的 `init_*` 脚本。

3. **顺序**: 如果使用多个数据库，建议按以下顺序初始化:
   - 主数据库 (PostgreSQL/ScyllaDB/MongoDB)
   - 分析数据库 (ClickHouse)
   - 审计日志 (Quickwit)

4. **密码安全**: 默认管理员密码为占位符，生产环境必须立即修改

5. **备份**: 在清空或重置数据前，请确保已备份重要数据

6. **权限**: Shell 脚本需要执行权限 (`chmod +x *.sh`)

7. **开发环境重建**: 默认 PostgreSQL 开发环境请优先使用根目录的 `quick-dev.sh` 或 `make db-rebuild`，它们会先执行 `backend db reset` 再执行 `backend db init`，避免继续走旧迁移路径。

## 配置参考

确保应用配置文件中的数据库连接信息与初始化脚本匹配:

```toml
# config/production.toml

[database]
backend = "postgres"  # postgres, scylla, mongodb, foundationdb

[database.postgres]
url = "postgresql://user:password@localhost:5432/uakweb"

[database.scylla]
nodes = ["localhost:9042"]
keyspace = "uakweb"

[database.mongodb]
url = "mongodb://localhost:27017"
database = "uakweb"

[analytics]
enabled = true
backend = "clickhouse"

[analytics.clickhouse]
url = "http://localhost:8123"
database = "uakweb_analytics"

[audit]
enabled = true
backend = "quickwit"

[audit.quickwit]
url = "http://localhost:7280"
index = "audit-logs"
```

## 故障排除

### PostgreSQL 连接失败
```bash
# 检查服务状态
systemctl status postgresql
# 检查监听端口
netstat -tlnp | grep 5432
```

### ScyllaDB 连接失败
```bash
# 检查节点状态
nodetool status
# 检查 CQL 端口
netstat -tlnp | grep 9042
```

### MongoDB 连接失败
```bash
# 检查服务状态
systemctl status mongod
# 检查连接
mongosh --eval "db.adminCommand('ping')"
```

### ClickHouse 查询超时
```bash
# 增加超时时间
clickhouse-client --send_timeout=300 --receive_timeout=300
```

### Quickwit 索引失败
```bash
# 检查服务健康状态
curl http://localhost:7280/health/readyz
# 查看日志
docker logs quickwit
```
