#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
Generate complete initialization scripts for all backends
to ensure all 37 tables are properly defined.
"""

import re
from pathlib import Path

# 完整的 37 张表清单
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

def parse_tables_from_file(filepath):
    """从初始化脚本中解析已存在的表"""
    with open(filepath, 'r') as f:
        content = f.read()
    
    if filepath.endswith('.sql'):
        # MySQL / SQLite / PostgreSQL
        pattern = r'CREATE TABLE(?:\s+IF NOT EXISTS)?\s+(?:`)?([a-z_]+)(?:`)?'
    elif filepath.endswith('.cql'):
        # ScyllaDB
        pattern = r'CREATE TABLE\s+([a-z_]+)'
    elif filepath.endswith('.js'):
        # MongoDB
        pattern = r'db\.([a-z_]+)\.|createCollection\(["\']([a-z_]+)'
    else:
        pattern = None
    
    if not pattern:
        return set()
    
    matches = re.findall(pattern, content)
    # 处理 MongoDB 的捕获组（可能返回元组）
    tables = set()
    for match in matches:
        if isinstance(match, tuple):
            tables.update(t for t in match if t)
        else:
            tables.add(match)
    
    return tables

def get_missing_tables(existing):
    """获取缺失的表"""
    return sorted(set(REQUIRED_TABLES) - existing)

def generate_mongodb_supplement():
    """为 MongoDB 生成所有缺失集合的补充脚本"""
    script_lines = [
        "// ============================================================================",
        "// MongoDB 补充初始化 - 创建所有缺失集合",
        "// ============================================================================",
        "",
    ]
    
    # 读取已有集合
    existing = parse_tables_from_file('init_mongodb.js')
    missing = get_missing_tables(existing)
    
    print(f"MongoDB: 已有 {len(existing)} 个集合，缺失 {len(missing)} 个")
    print(f"  缺失集合: {', '.join(missing[:5])}...")
    
    for i, table in enumerate(missing, 1):
        script_lines.append(f"// {i}. {table.upper()}")
        script_lines.append(f"db.createCollection('{table}');")
        if table == 'casbin_rule' or table == 'casbin_rules':
            script_lines.append(f"db.{table}.createIndex({{ ptype: 1, v0: 1, v1: 1 }});")
        elif 'user' in table:
            script_lines.append(f"db.{table}.createIndex({{ app_id: 1 }});")
        elif 'message' in table or 'pts' in table or 'qts' in table or 'seq' in table:
            script_lines.append(f"db.{table}.createIndex({{ app_id: 1, created_at: -1 }});")
        else:
            script_lines.append(f"db.{table}.createIndex({{ app_id: 1 }});")
        script_lines.append("")
    
    script_lines.append("print(`MongoDB: 已创建 ${arguments.length || 0} 个补充集合`);")
    
    return '\n'.join(script_lines), missing

def generate_scylladb_supplement():
    """为 ScyllaDB 生成所有缺失表的补充脚本"""
    script_lines = [
        "-- ============================================================================",
        "-- ScyllaDB 补充初始化 - 创建所有缺失表",
        "-- ============================================================================",
        "",
    ]
    
    # 读取已有表
    existing = parse_tables_from_file('init_scylla.cql')
    missing = get_missing_tables(existing)
    
    print(f"ScyllaDB: 已有 {len(existing)} 张表，缺失 {len(missing)} 张")
    print(f"  缺失表: {', '.join(missing[:5])}...")
    
    for i, table in enumerate(missing, 1):
        script_lines.append(f"-- {i}. {table.upper()}")
        # 生成最小的表定义
        if table == 'admin_logs':
            script_lines.extend([
                "CREATE TABLE IF NOT EXISTS admin_logs (",
                "  app_id bigint,",
                "  peer_id bigint,",
                "  action text,",
                "  created_at timestamp,",
                "  PRIMARY KEY ((app_id), created_at, peer_id)",
                ");",
            ])
        elif table == 'audit_logs':
            script_lines.extend([
                "CREATE TABLE IF NOT EXISTS audit_logs (",
                "  tenant_id uuid,",
                "  id uuid,",
                "  user_id bigint,",
                "  action text,",
                "  created_at timestamp,",
                "  PRIMARY KEY ((tenant_id), created_at, id)",
                ");",
            ])
        elif 'counter' in table or 'queue' in table:
            script_lines.extend([
                f"CREATE TABLE IF NOT EXISTS {table} (",
                "  app_id bigint,",
                "  peer_id bigint,",
                "  counter bigint,",
                "  PRIMARY KEY ((app_id, peer_id), counter)",
                ");",
            ])
        else:
            script_lines.extend([
                f"CREATE TABLE IF NOT EXISTS {table} (",
                "  app_id bigint,",
                "  id uuid,",
                "  created_at timestamp,",
                f"  PRIMARY KEY ((app_id), created_at, id)",
                ");",
            ])
        script_lines.append("")
    
    return '\n'.join(script_lines), missing

def generate_fdb_supplement():
    """为 FoundationDB 生成所有缺失键前缀的初始化"""
    script_lines = [
        "#!/bin/bash",
        "# ============================================================================",
        "# FoundationDB 补充初始化 - 初始化所有缺失键前缀",
        "# ============================================================================",
        "",
        "set -e",
        "source ./init_foundationdb.sh  # 导入状态函数",
        "",
    ]
    
    # 读取已有键
    existing = parse_tables_from_file('init_foundationdb.sh')
    missing = get_missing_tables(existing)
    
    print(f"FoundationDB: 已有 {len(existing)} 个键前缀，缺失 {len(missing)} 个")
    print(f"  缺失前缀: {', '.join(missing[:5])}...")
    
    script_lines.append("# 初始化缺失的键前缀")
    for i, table in enumerate(missing, 1):
        script_lines.append(f"# {i}. {table.upper()}")
        script_lines.append(f"fdbcli --exec \"set {table}/schema_initialized '1'\" 2>/dev/null || true")
    
    script_lines.append("")
    script_lines.append("print_status 'FoundationDB 补充初始化完成'")
    
    return '\n'.join(script_lines), missing

if __name__ == '__main__':
    init_dir = Path('.')
    
    # 生成 MongoDB 补充脚本
    print("\n=== 生成 MongoDB 补充脚本 ===")
    mongo_supplement, mongo_missing = generate_mongodb_supplement()
    
    print("\n=== 生成 ScyllaDB 补充脚本 ===")
    scylla_supplement, scylla_missing = generate_scylladb_supplement()
    
    print("\n=== 生成 FoundationDB 补充脚本 ===")
    fdb_supplement, fdb_missing = generate_fdb_supplement()
    
    print(f"\n=== 摘要 ===")
    print(f"MongoDB: 缺失 {len(mongo_missing)} 个集合")
    print(f"ScyllaDB: 缺失 {len(scylla_missing)} 张表")
    print(f"FoundationDB: 缺失 {len(fdb_missing)} 个键前缀")
    
    # 输出补充脚本
    with open('init_mongodb_supplement.js', 'w') as f:
        f.write(mongo_supplement)
    print(f"\n已生成: init_mongodb_supplement.js")
    
    with open('init_scylla_supplement.cql', 'w') as f:
        f.write(scylla_supplement)
    print(f"已生成: init_scylla_supplement.cql")
    
    with open('init_foundationdb_supplement.sh', 'w') as f:
        f.write(fdb_supplement)
    print(f"已生成: init_foundationdb_supplement.sh")
