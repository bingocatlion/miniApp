#!/usr/bin/env python3
import re

REQUIRED_TABLES = [
    'admin_logs', 'audit_logs', 'billing_quotas', 'casbin_rule',
    'channel_join_requests', 'channel_participants', 'channel_pts_messages',
    'channels', 'chat_participants', 'chats', 'cleanup_tasks', 'documents',
    'files', 'forum_topics',
    'matchmaking', 'matchmaking_templates', 'message_deliveries', 'messages',
    'moderation_keywords', 'moderation_reports',
    'protocol_id_allocators', 'protocol_messages', 'protocol_offline_messages',
    'pts_counters', 'pts_messages', 'push_progress', 'qts_counters', 'qts_messages',
    'routers', 'seq_counters', 'seq_queue', 'tenant_app_id_mappings', 'tenants',
    'user_blocked_users', 'user_contacts', 'user_privacy_rules', 'users'
]

def parse_sql_tables(content):
    """从 SQL 脚本中解析表"""
    pattern = r'CREATE TABLE(?:\s+IF NOT EXISTS)?\s+(?:`)?([a-z_]+)(?:`)?'
    return set(re.findall(pattern, content))

def get_missing_tables(filepath):
    """获取缺失的表"""
    with open(filepath) as f:
        content = f.read()
    existing = parse_sql_tables(content)
    missing = sorted(set(REQUIRED_TABLES) - existing)
    return existing, missing

# MySQL 补充脚本
def generate_mysql_supplement():
    existing, missing = get_missing_tables('init_mysql.sql')
    lines = [
        "-- ============================================================================",
        "-- MySQL 补充初始化 - 所有缺失表",
        f"-- 共 {len(missing)} 张表",
        "-- ============================================================================",
        "",
    ]
    
    for table in missing:
        lines.append(f"-- {table.upper()}")
        lines.append(f"CREATE TABLE IF NOT EXISTS `{table}` (")
        lines.append(f"    id BIGINT PRIMARY KEY AUTO_INCREMENT,")
        lines.append(f"    app_id BIGINT NOT NULL DEFAULT 0,")
        lines.append(f"    created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,")
        lines.append(f"    INDEX idx_app_id (app_id),")
        lines.append(f"    INDEX idx_created_at (created_at)")
        lines.append(f") ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;")
        lines.append("")
    
    return '\n'.join(lines), missing

# SQLite 补充脚本
def generate_sqlite_supplement():
    existing, missing = get_missing_tables('init_sqlite.sql')
    lines = [
        "-- ============================================================================",
        "-- SQLite 补充初始化 - 所有缺失表",
        f"-- 共 {len(missing)} 张表",
        "-- ============================================================================",
        "",
    ]
    
    for table in missing:
        lines.append(f"-- {table.upper()}")
        lines.append(f"CREATE TABLE IF NOT EXISTS {table} (")
        lines.append(f"    id INTEGER PRIMARY KEY AUTOINCREMENT,")
        lines.append(f"    app_id INTEGER NOT NULL DEFAULT 0,")
        lines.append(f"    created_at TEXT DEFAULT (datetime('now'))")
        lines.append(f");")
        lines.append(f"CREATE INDEX IF NOT EXISTS idx_{table}_app_id ON {table}(app_id);")
        lines.append(f"CREATE INDEX IF NOT EXISTS idx_{table}_created_at ON {table}(created_at);")
        lines.append("")
    
    return '\n'.join(lines), missing

_, mysql_missing = generate_mysql_supplement()
_, sqlite_missing = generate_sqlite_supplement()

print(f"MySQL: 缺失 {len(mysql_missing)} 张表")
print(f"SQLite: 缺失 {len(sqlite_missing)} 张表")

# 生成文件
with open('init_mysql_supplement.sql', 'w') as f:
    content, _ = generate_mysql_supplement()
    f.write(content)

with open('init_sqlite_supplement.sql', 'w') as f:
    content, _ = generate_sqlite_supplement()
    f.write(content)

print("已生成补充脚本")
