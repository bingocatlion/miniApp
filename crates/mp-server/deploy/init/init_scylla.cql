-- ============================================================================
-- ScyllaDB / Cassandra 初始化脚本
-- UakWeb Backend Database Schema
-- ============================================================================
-- 使用方法:
--   cqlsh -f init_scylla.cql
-- 或在 Docker/Podman 中:
--   podman exec -i uakweb-scylla cqlsh < init_scylla.cql
-- ============================================================================

-- 创建 Keyspace
CREATE KEYSPACE IF NOT EXISTS uakweb
WITH replication = {
    'class': 'SimpleStrategy',
    'replication_factor': 1
}
AND durable_writes = true;

USE uakweb;

-- ============================================================================
-- 租户表
-- ============================================================================
CREATE TABLE IF NOT EXISTS tenants (
    id UUID PRIMARY KEY,
    name TEXT,
    domain TEXT,
    config TEXT,  -- JSON 字符串
    status TEXT,
    created_at TIMESTAMP,
    updated_at TIMESTAMP
);

-- 按域名查询的物化视图
CREATE MATERIALIZED VIEW IF NOT EXISTS tenants_by_domain AS
    SELECT * FROM tenants
    WHERE domain IS NOT NULL AND id IS NOT NULL
    PRIMARY KEY (domain, id);

-- ============================================================================
-- 用户表
-- ============================================================================
CREATE TABLE IF NOT EXISTS users (
    id BIGINT,
    tenant_id UUID,
    username TEXT,
    email TEXT,
    password_hash TEXT,
    real_name TEXT,
    avatar TEXT,
    phone TEXT,
    is_active BOOLEAN,
    created_at TIMESTAMP,
    updated_at TIMESTAMP,
    deleted_at TIMESTAMP,
    PRIMARY KEY ((tenant_id), id)
);

-- 按用户名查询
CREATE MATERIALIZED VIEW IF NOT EXISTS users_by_username AS
    SELECT * FROM users
    WHERE tenant_id IS NOT NULL AND username IS NOT NULL AND id IS NOT NULL
    PRIMARY KEY ((tenant_id, username), id);

-- 按邮箱查询
CREATE MATERIALIZED VIEW IF NOT EXISTS users_by_email AS
    SELECT * FROM users
    WHERE tenant_id IS NOT NULL AND email IS NOT NULL AND id IS NOT NULL
    PRIMARY KEY ((tenant_id, email), id);

-- 全局用户 ID 查询
CREATE TABLE IF NOT EXISTS users_by_id (
    id BIGINT PRIMARY KEY,
    tenant_id UUID,
    username TEXT,
    email TEXT,
    password_hash TEXT,
    real_name TEXT,
    avatar TEXT,
    phone TEXT,
    is_active BOOLEAN,
    created_at TIMESTAMP,
    updated_at TIMESTAMP,
    deleted_at TIMESTAMP
);

-- ============================================================================
-- Device profile metadata (InitConnection bootstrap)
-- ============================================================================
CREATE TABLE IF NOT EXISTS device_profile_records (
    tenant_id uuid,
    app_id bigint,
    user_id bigint,
    device_id bigint,
    platform text,
    device_model text,
    system_version text,
    app_version text,
    locale text,
    capabilities text,
    created_at timestamp,
    last_seen_at timestamp,
    version bigint,
    PRIMARY KEY ((tenant_id, app_id, user_id), device_id)
) WITH CLUSTERING ORDER BY (device_id ASC);

-- ============================================================================
-- Authorization session aggregate and transactional outbox
-- ============================================================================
CREATE TABLE IF NOT EXISTS auth_session_aggregate (
    tenant_id uuid,
    app_id bigint,
    user_id bigint,
    device_id bigint,
    protocol_session_id bigint,
    auth_session_id uuid,
    row_kind text,
    token_hash text,
    token_prefix text,
    ip text,
    user_agent text,
    platform_id text,
    created_at timestamp,
    last_seen_at timestamp,
    expires_at timestamp,
    revoked_at timestamp,
    active boolean,
    event_id uuid,
    event_kind text,
    payload_reason text,
    status text,
    retry_count int,
    next_attempt_at timestamp,
    lease_owner text,
    lease_token uuid,
    lease_expires_at timestamp,
    last_error text,
    event_created_at timestamp,
    delivered_at timestamp,
    due_shard tinyint,
    due_at timestamp,
    PRIMARY KEY ((tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id), row_kind, due_shard, event_id)
);

CREATE MATERIALIZED VIEW IF NOT EXISTS auth_session_aggregate_by_event AS
    SELECT * FROM auth_session_aggregate
    WHERE event_id IS NOT NULL AND tenant_id IS NOT NULL AND app_id IS NOT NULL
      AND user_id IS NOT NULL AND device_id IS NOT NULL AND protocol_session_id IS NOT NULL
      AND auth_session_id IS NOT NULL AND row_kind IS NOT NULL AND due_shard IS NOT NULL
    PRIMARY KEY ((app_id, event_id), tenant_id, user_id, device_id, protocol_session_id, auth_session_id, row_kind, due_shard);

CREATE MATERIALIZED VIEW IF NOT EXISTS auth_session_aggregate_by_session AS
    SELECT * FROM auth_session_aggregate
    WHERE event_id IS NOT NULL AND tenant_id IS NOT NULL AND app_id IS NOT NULL
      AND user_id IS NOT NULL AND device_id IS NOT NULL AND protocol_session_id IS NOT NULL
      AND auth_session_id IS NOT NULL AND row_kind IS NOT NULL AND due_shard IS NOT NULL
    PRIMARY KEY ((app_id, auth_session_id), row_kind, due_shard, event_id, tenant_id, user_id, device_id, protocol_session_id);

CREATE MATERIALIZED VIEW IF NOT EXISTS auth_session_aggregate_due AS
    SELECT * FROM auth_session_aggregate
    WHERE event_id IS NOT NULL AND due_shard IS NOT NULL AND due_at IS NOT NULL AND tenant_id IS NOT NULL
      AND app_id IS NOT NULL AND user_id IS NOT NULL AND device_id IS NOT NULL
      AND protocol_session_id IS NOT NULL AND auth_session_id IS NOT NULL AND row_kind IS NOT NULL
    PRIMARY KEY ((due_shard), due_at, tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id, row_kind, event_id);

-- ============================================================================
-- Authorization policy aggregate and durable policy-event outbox
-- ============================================================================
CREATE TABLE IF NOT EXISTS authorization_policy_aggregate (
    tenant_id uuid,
    app_id bigint,
    user_id bigint,
    row_kind text,
    record_id uuid,
    authorization_ttl_days int,
    version bigint,
    updated_at timestamp,
    updated_by_session_id uuid,
    repair_pending boolean,
    repair_version bigint,
    repair_lease_owner text,
    repair_lease_token uuid,
    repair_lease_expires_at timestamp,
    old_ttl_days int,
    new_ttl_days int,
    policy_version bigint,
    actor_session_id uuid,
    occurred_at timestamp,
    policy_event_id uuid,
    policy_event_status text,
    policy_event_retry_count int,
    policy_event_next_attempt_at timestamp,
    policy_event_due_shard tinyint,
    policy_event_lease_owner text,
    policy_event_lease_token uuid,
    policy_event_lease_expires_at timestamp,
    policy_event_last_error text,
    policy_event_delivered_at timestamp,
    policy_event_due_at timestamp,
    PRIMARY KEY ((tenant_id, app_id, user_id), row_kind, record_id)
);

CREATE MATERIALIZED VIEW IF NOT EXISTS authorization_policy_event_by_id AS
    SELECT * FROM authorization_policy_aggregate
    WHERE policy_event_id IS NOT NULL AND tenant_id IS NOT NULL AND app_id IS NOT NULL
      AND user_id IS NOT NULL AND row_kind IS NOT NULL AND record_id IS NOT NULL
    PRIMARY KEY ((policy_event_id), tenant_id, app_id, user_id, row_kind, record_id);

CREATE MATERIALIZED VIEW IF NOT EXISTS authorization_policy_event_due AS
    SELECT * FROM authorization_policy_aggregate
    WHERE policy_event_due_shard IS NOT NULL AND tenant_id IS NOT NULL AND app_id IS NOT NULL
      AND user_id IS NOT NULL AND row_kind IS NOT NULL AND record_id IS NOT NULL
    PRIMARY KEY ((policy_event_due_shard), tenant_id, app_id, user_id, row_kind, record_id);

-- 兼容旧实现的 routers 表（保留）
CREATE TABLE IF NOT EXISTS routers (
    id INT,
    tenant_id UUID,
    parent_id INT,
    path TEXT,
    name TEXT,
    component TEXT,
    redirect TEXT,
    title TEXT,
    icon TEXT,
    order_no INT,
    status INT,
    hide_menu BOOLEAN,
    hide_breadcrumb BOOLEAN,
    hide_children_in_menu BOOLEAN,
    affix BOOLEAN,
    frame_src TEXT,
    permission_code TEXT,
    created_at TIMESTAMP,
    updated_at TIMESTAMP,
    deleted_at TIMESTAMP,
    PRIMARY KEY ((tenant_id), order_no, id)
) WITH CLUSTERING ORDER BY (order_no ASC, id ASC);

-- 全局菜单（旧实现）
CREATE TABLE IF NOT EXISTS routers_global (
    id INT PRIMARY KEY,
    parent_id INT,
    path TEXT,
    name TEXT,
    component TEXT,
    redirect TEXT,
    title TEXT,
    icon TEXT,
    order_no INT,
    status INT,
    hide_menu BOOLEAN,
    hide_breadcrumb BOOLEAN,
    hide_children_in_menu BOOLEAN,
    affix BOOLEAN,
    frame_src TEXT,
    permission_code TEXT,
    created_at TIMESTAMP,
    updated_at TIMESTAMP,
    deleted_at TIMESTAMP
);

-- 新仓储实现使用的 menus 表
CREATE TABLE IF NOT EXISTS menus (
    id INT,
    tenant_id UUID,
    parent_id INT,
    path TEXT,
    name TEXT,
    component TEXT,
    redirect TEXT,
    title TEXT,
    icon TEXT,
    order_no INT,
    status INT,
    hide_menu BOOLEAN,
    hide_breadcrumb BOOLEAN,
    hide_children_in_menu BOOLEAN,
    affix BOOLEAN,
    frame_src TEXT,
    permission_code TEXT,
    created_at TIMESTAMP,
    updated_at TIMESTAMP,
    deleted_at TIMESTAMP,
    PRIMARY KEY ((tenant_id), id)
);

-- 菜单 ID 计数器
CREATE TABLE IF NOT EXISTS counters (
    name TEXT PRIMARY KEY,
    value COUNTER
);

-- ============================================================================
-- Casbin 规则表
-- ============================================================================
-- 新仓储实现使用的 casbin_rule 表
CREATE TABLE IF NOT EXISTS casbin_rule (
    id UUID,
    ptype TEXT,
    v0 TEXT,
    v1 TEXT,
    v2 TEXT,
    v3 TEXT,
    v4 TEXT,
    v5 TEXT,
    PRIMARY KEY ((ptype), v0, v1, v2)
);

-- 旧实现兼容表（保留）
CREATE TABLE IF NOT EXISTS casbin_rules (
    ptype TEXT,
    v0 TEXT,
    v1 TEXT,
    v2 TEXT,
    v3 TEXT,
    v4 TEXT,
    v5 TEXT,
    PRIMARY KEY ((ptype), v0, v1, v2)
);

-- ============================================================================
-- 文件/文档存储表（当前仓储原生实现依赖）
-- ============================================================================
CREATE TABLE IF NOT EXISTS files (
    id UUID PRIMARY KEY,
    app_id BIGINT,
    uploader_id BIGINT,
    file_id TEXT,
    original_name TEXT,
    file_size BIGINT,
    md5_hash TEXT,
    mime_type TEXT,
    encrypt_type TEXT,
    content_type TEXT,
    storage_mode TEXT,
    bucket TEXT,
    storage_path TEXT,
    is_multipart BOOLEAN,
    multipart_upload_id TEXT,
    total_parts INT,
    uploaded_parts INT,
    upload_status TEXT,
    created_at TIMESTAMP,
    updated_at TIMESTAMP,
    completed_at TIMESTAMP,
    deleted_at TIMESTAMP,
    encryption_key TEXT,
    media_role TEXT,
    relation_flags INT,
    variant_type TEXT,
    variant_param_hash BIGINT,
    source_uuid TEXT,
    source_file_id TEXT,
    cover_file_id TEXT,
    cover_params_json TEXT,
    media_metadata_json TEXT,
    processing_status TEXT,
    processing_error_json TEXT
);

CREATE TABLE IF NOT EXISTS documents (
    id UUID PRIMARY KEY,
    app_id BIGINT,
    document_id TEXT,
    file_id UUID,
    decrypt_key TEXT,
    doc_type TEXT,
    creator_id BIGINT,
    metadata TEXT,
    description TEXT,
    created_at TIMESTAMP,
    updated_at TIMESTAMP,
    deleted_at TIMESTAMP
);

-- ============================================================================
-- StateBacked Chat/Channel 状态表
-- ============================================================================
CREATE TABLE IF NOT EXISTS chat_channel_state (
    partition TEXT,
    key TEXT,
    payload TEXT,
    updated_at TIMESTAMP,
    PRIMARY KEY ((partition), key)
);

-- 按用户查询角色
CREATE MATERIALIZED VIEW IF NOT EXISTS casbin_rules_by_user AS
    SELECT * FROM casbin_rules
    WHERE ptype IS NOT NULL AND v0 IS NOT NULL AND v1 IS NOT NULL AND v2 IS NOT NULL
    PRIMARY KEY ((v0), ptype, v1, v2);

-- ============================================================================
-- 消息表
-- ============================================================================
CREATE TABLE IF NOT EXISTS messages (
    id UUID,
    tenant_id UUID,
    sender_id BIGINT,
    message_type TEXT,
    target_type TEXT,
    target_id TEXT,
    content TEXT,
    metadata TEXT,  -- JSON 字符串
    created_at TIMESTAMP,
    PRIMARY KEY ((tenant_id), created_at, id)
) WITH CLUSTERING ORDER BY (created_at DESC, id ASC);

-- 按发送者查询
CREATE MATERIALIZED VIEW IF NOT EXISTS messages_by_sender AS
    SELECT * FROM messages
    WHERE tenant_id IS NOT NULL AND sender_id IS NOT NULL AND created_at IS NOT NULL AND id IS NOT NULL
    PRIMARY KEY ((sender_id), tenant_id, created_at, id)
    WITH CLUSTERING ORDER BY (tenant_id ASC, created_at DESC, id ASC);

-- ============================================================================
-- 消息投递记录表
-- ============================================================================
CREATE TABLE IF NOT EXISTS message_deliveries (
    id UUID,
    message_id UUID,
    user_id BIGINT,
    status TEXT,
    delivered_at TIMESTAMP,
    read_at TIMESTAMP,
    created_at TIMESTAMP,
    PRIMARY KEY ((user_id), created_at, id)
) WITH CLUSTERING ORDER BY (created_at DESC, id ASC);

-- 按消息查询投递
CREATE MATERIALIZED VIEW IF NOT EXISTS deliveries_by_message AS
    SELECT * FROM message_deliveries
    WHERE message_id IS NOT NULL AND user_id IS NOT NULL AND created_at IS NOT NULL AND id IS NOT NULL
    PRIMARY KEY ((message_id), user_id, created_at, id)
    WITH CLUSTERING ORDER BY (user_id ASC, created_at DESC, id ASC);

-- ============================================================================
-- 初始化默认数据
-- ============================================================================

-- 默认租户
INSERT INTO tenants (id, name, domain, config, status, created_at, updated_at)
VALUES (
    00000000-0000-0000-0000-000000000001,
    '默认租户',
    'default',
    '{"max_users": 1000}',
    'active',
    toTimestamp(now()),
    toTimestamp(now())
) IF NOT EXISTS;

-- 默认管理员用户
INSERT INTO users (id, tenant_id, username, email, password_hash, real_name, is_active, created_at, updated_at)
VALUES (
    1,
    00000000-0000-0000-0000-000000000001,
    'admin',
    'admin@example.com',
    '$argon2id$v=19$m=19456,t=2,p=1$fKZeNouyw2pWDIxeJ4S0Ow$YKR16ZC/dkeOHkWjGNEvdKwiadJISW6giJ857V2Kz0E',
    '超级管理员',
    true,
    toTimestamp(now()),
    toTimestamp(now())
) IF NOT EXISTS;

INSERT INTO users_by_id (id, tenant_id, username, email, password_hash, real_name, is_active, created_at, updated_at)
VALUES (
    1,
    00000000-0000-0000-0000-000000000001,
    'admin',
    'admin@example.com',
    '$argon2id$v=19$m=19456,t=2,p=1$fKZeNouyw2pWDIxeJ4S0Ow$YKR16ZC/dkeOHkWjGNEvdKwiadJISW6giJ857V2Kz0E',
    '超级管理员',
    true,
    toTimestamp(now()),
    toTimestamp(now())
) IF NOT EXISTS;

-- 默认菜单
INSERT INTO routers_global (id, parent_id, path, name, component, redirect, title, icon, order_no, status, hide_menu, created_at, updated_at)
VALUES (1, 0, '/dashboard', 'Dashboard', 'LAYOUT', '/dashboard/analysis', '仪表盘', 'ion:grid-outline', 1, 1, false, toTimestamp(now()), toTimestamp(now()))
IF NOT EXISTS;

INSERT INTO routers_global (id, parent_id, path, name, component, title, icon, order_no, status, hide_menu, created_at, updated_at)
VALUES (2, 1, 'analysis', 'Analysis', '/dashboard/analysis/index', '分析页', 'ion:stats-chart', 1, 1, false, toTimestamp(now()), toTimestamp(now()))
IF NOT EXISTS;

INSERT INTO routers_global (id, parent_id, path, name, component, redirect, title, icon, order_no, status, hide_menu, created_at, updated_at)
VALUES (3, 0, '/system', 'System', 'LAYOUT', '/system/account', '系统管理', 'ion:settings-outline', 99, 1, false, toTimestamp(now()), toTimestamp(now()))
IF NOT EXISTS;

-- 默认菜单（新仓储实现）
INSERT INTO menus (id, tenant_id, parent_id, path, name, component, redirect, title, icon, order_no, status,
           hide_menu, hide_breadcrumb, hide_children_in_menu, affix, frame_src, permission_code,
           created_at, updated_at, deleted_at)
VALUES (1, 00000000-0000-0000-0000-000000000001, 0, '/dashboard', 'Dashboard', 'LAYOUT',
    '/dashboard/analysis', '仪表盘', 'ion:grid-outline', 1, 1,
    false, false, false, false, null, null,
    toTimestamp(now()), toTimestamp(now()), null)
IF NOT EXISTS;

INSERT INTO menus (id, tenant_id, parent_id, path, name, component, redirect, title, icon, order_no, status,
           hide_menu, hide_breadcrumb, hide_children_in_menu, affix, frame_src, permission_code,
           created_at, updated_at, deleted_at)
VALUES (2, 00000000-0000-0000-0000-000000000001, 1, 'analysis', 'Analysis', '/dashboard/analysis/index',
    null, '分析页', 'ion:stats-chart', 1, 1,
    false, false, false, false, null, null,
    toTimestamp(now()), toTimestamp(now()), null)
IF NOT EXISTS;

INSERT INTO menus (id, tenant_id, parent_id, path, name, component, redirect, title, icon, order_no, status,
           hide_menu, hide_breadcrumb, hide_children_in_menu, affix, frame_src, permission_code,
           created_at, updated_at, deleted_at)
VALUES (3, 00000000-0000-0000-0000-000000000001, 0, '/system', 'System', 'LAYOUT',
    '/system/account', '系统管理', 'ion:settings-outline', 99, 1,
    false, false, false, false, null, null,
    toTimestamp(now()), toTimestamp(now()), null)
IF NOT EXISTS;

-- 默认 Casbin 策略
INSERT INTO casbin_rules (ptype, v0, v1, v2, v3, v4, v5)
VALUES ('p', 'admin', 'default', '*', '*', '', '')
IF NOT EXISTS;

INSERT INTO casbin_rules (ptype, v0, v1, v2, v3, v4, v5)
VALUES ('g', 'admin', 'admin', 'default', '', '', '')
IF NOT EXISTS;

INSERT INTO casbin_rule (id, ptype, v0, v1, v2, v3, v4, v5)
VALUES (11111111-1111-1111-1111-111111111111, 'p', 'admin', 'default', '*', '*', '', '')
IF NOT EXISTS;

INSERT INTO casbin_rule (id, ptype, v0, v1, v2, v3, v4, v5)
VALUES (22222222-2222-2222-2222-222222222222, 'g', 'admin', 'admin', 'default', '', '', '')
IF NOT EXISTS;

-- 初始化菜单计数器 (需要 UPDATE 来增加)
-- UPDATE counters SET value = value + 10 WHERE name = 'router_id';
-- ============================================================================
-- ScyllaDB 补充初始化 - 创建所有缺失表
-- ============================================================================

-- 1. ADMIN_LOGS
CREATE TABLE IF NOT EXISTS admin_logs (
  app_id bigint,
  peer_id bigint,
  action text,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, peer_id)
);

-- 2. AUDIT_LOGS
CREATE TABLE IF NOT EXISTS audit_logs (
  tenant_id uuid,
  id uuid,
  user_id bigint,
  action text,
  created_at timestamp,
  PRIMARY KEY ((tenant_id), created_at, id)
);

-- 3. BILLING_QUOTAS
CREATE TABLE IF NOT EXISTS billing_quotas (
  app_id bigint,
  id uuid,
  created_at timestamp,
    PRIMARY KEY ((app_id), created_at, id)
);

-- Physical device-token endpoint aggregate and durable invalidation intents.
CREATE TABLE IF NOT EXISTS device_token_endpoint_aggregate (
    tenant_id uuid,
    app_id bigint,
    token_type int,
    app_sandbox boolean,
    token_hash text,
    row_kind text,
    row_id uuid,
    encrypted_token blob,
    token_key_version bigint,
    encrypted_secret blob,
    secret_key_version bigint,
    no_muted boolean,
    owner_snapshot text,
    version bigint,
    created_at timestamp,
    updated_at timestamp,
    event_id uuid,
    event_kind text,
    event_version bigint,
    event_created_at timestamp,
    status text,
    retry_count int,
    next_attempt_at timestamp,
    lease_owner text,
    lease_token uuid,
    lease_expires_at timestamp,
    last_error text,
    delivered_at timestamp,
    PRIMARY KEY ((tenant_id, app_id, token_type, app_sandbox, token_hash), row_kind, row_id)
);

CREATE TABLE IF NOT EXISTS device_token_endpoint_owner_lookup (
    tenant_id uuid,
    app_id bigint,
    user_id bigint,
    device_id bigint,
    token_type int,
    app_sandbox boolean,
    token_hash text,
    PRIMARY KEY ((tenant_id, app_id, user_id, device_id), token_type, app_sandbox, token_hash)
);

CREATE TABLE IF NOT EXISTS device_token_endpoint_key_version_lookup (
    tenant_id uuid,
    app_id bigint,
    key_version bigint,
    material_kind text,
    token_type int,
    app_sandbox boolean,
    token_hash text,
    PRIMARY KEY ((tenant_id, app_id, key_version), material_kind, token_type, app_sandbox, token_hash)
);

-- 4. CASBIN_RULE
CREATE TABLE IF NOT EXISTS casbin_rule (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 5. CHANNEL_JOIN_REQUESTS
CREATE TABLE IF NOT EXISTS channel_join_requests (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 6. CHANNEL_PARTICIPANTS
CREATE TABLE IF NOT EXISTS channel_participants (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 7. CHANNEL_PTS_MESSAGES
CREATE TABLE IF NOT EXISTS channel_pts_messages (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 8. CHANNELS
CREATE TABLE IF NOT EXISTS channels (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 9. CHAT_PARTICIPANTS
CREATE TABLE IF NOT EXISTS chat_participants (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 10. CHATS
CREATE TABLE IF NOT EXISTS chats (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 11. CLEANUP_TASKS
CREATE TABLE IF NOT EXISTS cleanup_tasks (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 12. DOCUMENTS
CREATE TABLE IF NOT EXISTS documents (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- (13/14 FEDERATION_SERVERS/FEDERATION_TOKENS removed: federation deleted by user decision 2026-10-27)

-- 15. FILES
CREATE TABLE IF NOT EXISTS files (
  app_id bigint,
  id uuid,
  media_role text,
  relation_flags int,
  variant_type text,
  variant_param_hash bigint,
  source_uuid text,
  source_file_id text,
  cover_file_id text,
  cover_params_json text,
  media_metadata_json text,
  processing_status text,
  processing_error_json text,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 16. FORUM_TOPICS
CREATE TABLE IF NOT EXISTS forum_topics (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 16. DIALOGS (用户会话/对话列表 - 支持多租户隔离)
CREATE TABLE IF NOT EXISTS dialogs (
  app_id              BIGINT,
  peer_type           INT,
  peer_id             BIGINT,
  top_message         BIGINT,
  read_inbox_max      BIGINT,
  read_outbox_max     BIGINT,
  unread_count        BIGINT,
  unread_mentions     BIGINT,
  unread_reactions    BIGINT,
  pts                 BIGINT,
  folder_id           BIGINT,
  ttl_period          INT,
  has_draft           INT,
  pinned_order        BIGINT,
  is_pinned           INT,
  is_unread_mark      INT,
  notify_mute_until   BIGINT,
  notify_settings     BLOB,
  updated_at          BIGINT,
  PRIMARY KEY ((app_id), peer_type, peer_id)
);

-- 17. MATCHMAKING
CREATE TABLE IF NOT EXISTS matchmaking (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 18. MATCHMAKING_TEMPLATES
CREATE TABLE IF NOT EXISTS matchmaking_templates (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 19. MESSAGE_DELIVERIES
CREATE TABLE IF NOT EXISTS message_deliveries (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 20. MESSAGES
CREATE TABLE IF NOT EXISTS messages (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 21. MODERATION_KEYWORDS
CREATE TABLE IF NOT EXISTS moderation_keywords (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 22. MODERATION_REPORTS
CREATE TABLE IF NOT EXISTS moderation_reports (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 23. PEER_MESSAGE_COUNTERS
CREATE TABLE IF NOT EXISTS peer_message_counters (
  app_id bigint,
  peer_id bigint,
  counter bigint,
  PRIMARY KEY ((app_id, peer_id), counter)
);

-- 24. PROTOCOL_ID_ALLOCATORS
CREATE TABLE IF NOT EXISTS protocol_id_allocators (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 25. PROTOCOL_MESSAGES
CREATE TABLE IF NOT EXISTS protocol_messages (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 26. PROTOCOL_OFFLINE_MESSAGES
CREATE TABLE IF NOT EXISTS protocol_offline_messages (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 27. PTS_COUNTERS
CREATE TABLE IF NOT EXISTS pts_counters (
  app_id bigint,
  peer_id bigint,
  counter bigint,
  PRIMARY KEY ((app_id, peer_id), counter)
);

-- 28. PTS_MESSAGES
CREATE TABLE IF NOT EXISTS pts_messages (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 29. PUSH_PROGRESS
CREATE TABLE IF NOT EXISTS push_progress (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 30. QTS_COUNTERS
CREATE TABLE IF NOT EXISTS qts_counters (
  app_id bigint,
  peer_id bigint,
  counter bigint,
  PRIMARY KEY ((app_id, peer_id), counter)
);

-- 31. QTS_MESSAGES
CREATE TABLE IF NOT EXISTS qts_messages (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 32. ROUTERS
CREATE TABLE IF NOT EXISTS routers (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 33. SEQ_COUNTERS
CREATE TABLE IF NOT EXISTS seq_counters (
  app_id bigint,
  peer_id bigint,
  counter bigint,
  PRIMARY KEY ((app_id, peer_id), counter)
);

-- 34. SEQ_QUEUE
CREATE TABLE IF NOT EXISTS seq_queue (
  app_id bigint,
  peer_id bigint,
  counter bigint,
  PRIMARY KEY ((app_id, peer_id), counter)
);

-- 35. TENANT_APP_ID_MAPPINGS
CREATE TABLE IF NOT EXISTS tenant_app_id_mappings (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 36. TENANTS
CREATE TABLE IF NOT EXISTS tenants (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 37. USER_BLOCKED_USERS
CREATE TABLE IF NOT EXISTS user_blocked_users (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 38. USER_CONTACTS
CREATE TABLE IF NOT EXISTS user_contacts (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 39. USER_PRIVACY_RULES
CREATE TABLE IF NOT EXISTS user_privacy_rules (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);

-- 40. USERS
CREATE TABLE IF NOT EXISTS users (
  app_id bigint,
  id uuid,
  created_at timestamp,
  PRIMARY KEY ((app_id), created_at, id)
);
