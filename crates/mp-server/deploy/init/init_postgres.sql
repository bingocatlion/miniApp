-- ============================================================================
-- PostgreSQL 初始化脚本（完整迁移快照）
-- UakWeb Backend Database Schema
-- ============================================================================
-- 说明:
-- 1) 本脚本内联 backend/migrations/*/up.sql 的结构与演进逻辑
-- 2) 补充了 schema.rs 需要但迁移未显式创建的 billing_quotas 表
-- 3) 保留默认租户/管理员/基础菜单/Casbin 种子
-- ============================================================================

CREATE EXTENSION IF NOT EXISTS "uuid-ossp";
CREATE EXTENSION IF NOT EXISTS "pgcrypto";

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/00000000000000_diesel_initial_setup/up.sql
-- --------------------------------------------------------------------------
-- This file was automatically created by Diesel to setup helper functions
-- and other internal bookkeeping. This file is safe to edit, any future
-- changes will be added to existing projects as new migrations.




-- Sets up a trigger for the given table to automatically set a column called
-- `updated_at` whenever the row is modified (unless `updated_at` was included
-- in the modified columns)
--
-- # Example
--
-- ```sql
-- CREATE TABLE users (id SERIAL PRIMARY KEY, updated_at TIMESTAMP NOT NULL DEFAULT NOW());
--
-- SELECT diesel_manage_updated_at('users');
-- ```
CREATE OR REPLACE FUNCTION diesel_manage_updated_at(_tbl regclass) RETURNS VOID AS $$
BEGIN
    EXECUTE format('CREATE TRIGGER set_updated_at BEFORE UPDATE ON %s
                    FOR EACH ROW EXECUTE PROCEDURE diesel_set_updated_at()', _tbl);
END;
$$ LANGUAGE plpgsql;

CREATE OR REPLACE FUNCTION diesel_set_updated_at() RETURNS trigger AS $$
BEGIN
    IF (
        NEW IS DISTINCT FROM OLD AND
        NEW.updated_at IS NOT DISTINCT FROM OLD.updated_at
    ) THEN
        NEW.updated_at := current_timestamp;
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2024-12-23-000001_create_tenants/up.sql
-- --------------------------------------------------------------------------
-- 创建租户表
CREATE TABLE tenants (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    name VARCHAR(100) NOT NULL,
    domain VARCHAR(100) UNIQUE NOT NULL,
    config JSONB DEFAULT '{}',
    status VARCHAR(20) DEFAULT 'active',
    created_at TIMESTAMPTZ DEFAULT NOW() NOT NULL,
    updated_at TIMESTAMPTZ DEFAULT NOW() NOT NULL
);

-- 创建索引
CREATE INDEX idx_tenants_domain ON tenants(domain);
CREATE INDEX idx_tenants_status ON tenants(status);

-- 插入默认租户
INSERT INTO tenants (id, name, domain, config, status)
VALUES (
    '00000000-0000-0000-0000-000000000001',
    '默认租户',
    'default',
    '{"max_users": 1000}',
    'active'
);

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2024-12-23-000002_create_users/up.sql
-- --------------------------------------------------------------------------
-- 创建用户表 (迁移自 gf-vben user表)
CREATE TABLE users (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    username VARCHAR(50) NOT NULL,
    email VARCHAR(100) NOT NULL,
    password_hash VARCHAR(255) NOT NULL,
    real_name VARCHAR(100),
    avatar VARCHAR(500),
    phone VARCHAR(20),
    is_active BOOLEAN DEFAULT TRUE NOT NULL,
    created_at TIMESTAMPTZ DEFAULT NOW() NOT NULL,
    updated_at TIMESTAMPTZ DEFAULT NOW() NOT NULL,
    deleted_at TIMESTAMPTZ,
    CONSTRAINT unique_tenant_username UNIQUE(tenant_id, username),
    CONSTRAINT unique_tenant_email UNIQUE(tenant_id, email)
);

-- 创建索引
CREATE INDEX idx_users_tenant_id ON users(tenant_id);
CREATE INDEX idx_users_username ON users(username);
CREATE INDEX idx_users_email ON users(email);
CREATE INDEX idx_users_is_active ON users(is_active);
CREATE INDEX idx_users_deleted_at ON users(deleted_at) WHERE deleted_at IS NULL;

-- 插入默认管理员用户 (密码: admin123, 使用 argon2 哈希)
-- 注意: 生产环境应使用真实的 argon2 哈希值
INSERT INTO users (id, tenant_id, username, email, password_hash, real_name, is_active)
VALUES (
    '00000000-0000-0000-0000-000000000001',
    '00000000-0000-0000-0000-000000000001',
    'admin',
    'admin@example.com',
    '$argon2id$v=19$m=19456,t=2,p=1$fKZeNouyw2pWDIxeJ4S0Ow$YKR16ZC/dkeOHkWjGNEvdKwiadJISW6giJ857V2Kz0E',
    '超级管理员',
    TRUE
);

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2024-12-23-000003_create_routers/up.sql
-- --------------------------------------------------------------------------
-- 创建菜单/路由表 (迁移自 gf-vben router表)
CREATE TABLE routers (
    id SERIAL PRIMARY KEY,
    tenant_id UUID REFERENCES tenants(id) ON DELETE CASCADE,
    parent_id INTEGER DEFAULT 0 NOT NULL,
    path VARCHAR(255) NOT NULL,
    name VARCHAR(255) NOT NULL,
    component VARCHAR(255),
    redirect VARCHAR(255),
    title VARCHAR(255) NOT NULL,
    icon VARCHAR(50),
    order_no INTEGER DEFAULT 0 NOT NULL,
    status INTEGER DEFAULT 1 NOT NULL,
    hide_menu BOOLEAN DEFAULT FALSE NOT NULL,
    hide_breadcrumb BOOLEAN DEFAULT FALSE NOT NULL,
    hide_children_in_menu BOOLEAN DEFAULT FALSE NOT NULL,
    affix BOOLEAN DEFAULT FALSE NOT NULL,
    frame_src VARCHAR(500),
    permission_code VARCHAR(100),
    created_at TIMESTAMPTZ DEFAULT NOW() NOT NULL,
    updated_at TIMESTAMPTZ DEFAULT NOW() NOT NULL,
    deleted_at TIMESTAMPTZ
);

-- 创建索引
CREATE INDEX idx_routers_tenant_id ON routers(tenant_id);
CREATE INDEX idx_routers_parent_id ON routers(parent_id);
CREATE INDEX idx_routers_status ON routers(status);
CREATE INDEX idx_routers_order_no ON routers(order_no);
CREATE INDEX idx_routers_deleted_at ON routers(deleted_at) WHERE deleted_at IS NULL;

-- 插入默认菜单 (租户为NULL表示系统级菜单)
INSERT INTO routers (tenant_id, parent_id, path, name, component, redirect, title, icon, order_no, status)
VALUES 
    -- Dashboard
    (NULL, 0, '/dashboard', 'Dashboard', 'LAYOUT', '/dashboard/analysis', '仪表盘', 'ion:grid-outline', 1, 1),
    (NULL, 1, 'analysis', 'Analysis', '/dashboard/analysis/index', NULL, '分析页', 'ion:stats-chart', 1, 1),
    (NULL, 1, 'workbench', 'Workbench', '/dashboard/workbench/index', NULL, '工作台', 'ion:desktop-outline', 2, 1),
    
    -- System Management
    (NULL, 0, '/system', 'System', 'LAYOUT', '/system/account', '系统管理', 'ion:settings-outline', 99, 1),
    (NULL, 4, 'account', 'AccountManagement', '/demo/system/account/index', NULL, '账号管理', 'ion:person-outline', 1, 1),
    (NULL, 4, 'role', 'RoleManagement', '/demo/system/role/index', NULL, '角色管理', 'ion:people-outline', 2, 1),
    (NULL, 4, 'menu', 'MenuManagement', '/demo/system/menu/index', NULL, '菜单管理', 'ion:menu-outline', 3, 1);

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2024-12-23-000004_create_casbin_rule/up.sql
-- --------------------------------------------------------------------------
-- 创建 Casbin 规则表 (用于 diesel-adapter)
CREATE TABLE casbin_rule (
    id SERIAL PRIMARY KEY,
    ptype VARCHAR(12) NOT NULL,
    v0 VARCHAR(128) NOT NULL DEFAULT '',
    v1 VARCHAR(128) NOT NULL DEFAULT '',
    v2 VARCHAR(128) NOT NULL DEFAULT '',
    v3 VARCHAR(128) NOT NULL DEFAULT '',
    v4 VARCHAR(128) NOT NULL DEFAULT '',
    v5 VARCHAR(128) NOT NULL DEFAULT ''
);

-- 创建索引
CREATE INDEX idx_casbin_rule_ptype ON casbin_rule(ptype);
CREATE INDEX idx_casbin_rule_v0 ON casbin_rule(v0);
CREATE INDEX idx_casbin_rule_v1 ON casbin_rule(v1);

-- 插入默认策略 (RBAC with Domains)
-- 策略格式: p, sub, dom, obj, act
-- 角色继承格式: g, user, role, domain

-- 超级管理员角色策略 (默认租户)
INSERT INTO casbin_rule (ptype, v0, v1, v2, v3) VALUES
    ('p', 'admin', 'default', '*', '*'),
    ('p', 'admin', 'default', '/dashboard/*', 'read'),
    ('p', 'admin', 'default', '/system/*', 'read'),
    ('p', 'admin', 'default', '/system/*', 'write');

-- 普通用户角色策略
INSERT INTO casbin_rule (ptype, v0, v1, v2, v3) VALUES
    ('p', 'user', 'default', '/dashboard/*', 'read');

-- 用户-角色关联 (g, user_id, role, domain)
INSERT INTO casbin_rule (ptype, v0, v1, v2) VALUES
    ('g', '00000000-0000-0000-0000-000000000001', 'admin', 'default');

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2024-12-23-000005_create_messages/up.sql
-- --------------------------------------------------------------------------
-- 创建消息表
CREATE TABLE messages (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    sender_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    message_type VARCHAR(50) NOT NULL,  -- 'Notification', 'Chat', 'System', 'Broadcast'
    target_type VARCHAR(50) NOT NULL,   -- 'User', 'Role', 'Tenant', 'All'
    target_id VARCHAR(255),             -- 目标ID (用户ID、角色名等)
    content TEXT NOT NULL,
    metadata JSONB DEFAULT '{}',
    created_at TIMESTAMPTZ DEFAULT NOW() NOT NULL
);

-- 消息投递记录表
CREATE TABLE message_deliveries (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    message_id UUID NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    status VARCHAR(20) DEFAULT 'pending' NOT NULL,  -- 'pending', 'delivered', 'read', 'failed'
    delivered_at TIMESTAMPTZ,
    read_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ DEFAULT NOW() NOT NULL,
    CONSTRAINT unique_message_user UNIQUE(message_id, user_id)
);

-- 创建索引
CREATE INDEX idx_messages_tenant_id ON messages(tenant_id);
CREATE INDEX idx_messages_sender_id ON messages(sender_id);
CREATE INDEX idx_messages_message_type ON messages(message_type);
CREATE INDEX idx_messages_created_at ON messages(created_at DESC);

CREATE INDEX idx_message_deliveries_message_id ON message_deliveries(message_id);
CREATE INDEX idx_message_deliveries_user_id ON message_deliveries(user_id);
CREATE INDEX idx_message_deliveries_status ON message_deliveries(status);

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2024-12-27-000001_create_files/up.sql
-- --------------------------------------------------------------------------
-- 创建文件表
-- 文件ID结构: 时间戳_用户ID的hashid_附件类型(uint8)_文件类型(uint8)_文件uuid

-- 附件类型枚举 (用于描述加密方式)
CREATE TYPE attachment_encrypt_type AS ENUM (
    'none',           -- 0: 不加密
    'aes_cbc',        -- 1: AES-CBC加密
    'aes_gcm',        -- 2: AES-GCM加密
    'chacha20'        -- 3: ChaCha20加密
);

-- 文件类型枚举
CREATE TYPE file_content_type AS ENUM (
    'unknown',        -- 0: 未知类型
    'image',          -- 1: 图片
    'video',          -- 2: 视频
    'audio',          -- 3: 音频
    'document',       -- 4: 文档 (PDF, DOC等)
    'archive',        -- 5: 压缩包
    'text',           -- 6: 文本文件
    'gif',            -- 7: GIF动图
    'other'           -- 8: 其他
);

-- 上传状态枚举
CREATE TYPE upload_status AS ENUM (
    'pending',        -- 待上传
    'uploading',      -- 上传中
    'completed',      -- 已完成
    'failed'          -- 上传失败
);

-- 存储模式枚举
CREATE TYPE storage_mode AS ENUM (
    'local',          -- 本地存储
    'proxy_s3',       -- 代理S3存储
    'direct_s3'       -- 直接S3存储
);

-- 文件表
CREATE TABLE files (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    uploader_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    
    -- 文件ID (按照规范格式: 时间戳_用户哈希_附件类型_文件类型_uuid)
    file_id VARCHAR(200) NOT NULL UNIQUE,
    
    -- 文件基本信息
    original_name VARCHAR(255) NOT NULL,
    file_size BIGINT NOT NULL,
    md5_hash VARCHAR(32) NOT NULL,
    mime_type VARCHAR(100),
    
    -- 类型信息
    encrypt_type attachment_encrypt_type NOT NULL DEFAULT 'none',
    content_type file_content_type NOT NULL DEFAULT 'unknown',
    
    -- 存储信息
    storage_mode storage_mode NOT NULL DEFAULT 'local',
    bucket VARCHAR(100) NOT NULL,
    storage_path VARCHAR(500) NOT NULL,

    -- 分片上传信息
    is_multipart BOOLEAN DEFAULT FALSE,
    multipart_upload_id VARCHAR(200),
    total_parts INTEGER,
    uploaded_parts INTEGER DEFAULT 0,
    upload_status upload_status NOT NULL DEFAULT 'pending',
    
    -- 时间戳
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    completed_at TIMESTAMPTZ,
    
    -- 软删除
    deleted_at TIMESTAMPTZ
);

-- 索引
CREATE INDEX idx_files_tenant_id ON files(tenant_id);
CREATE INDEX idx_files_uploader_id ON files(uploader_id);
CREATE INDEX idx_files_file_id ON files(file_id);
CREATE INDEX idx_files_md5_hash ON files(md5_hash);
CREATE INDEX idx_files_bucket ON files(bucket);
CREATE INDEX idx_files_bucket_md5 ON files(bucket, md5_hash);
CREATE INDEX idx_files_upload_status ON files(upload_status);
CREATE INDEX idx_files_created_at ON files(created_at);
CREATE INDEX idx_files_deleted_at ON files(deleted_at) WHERE deleted_at IS NULL;

-- 更新时间触发器
CREATE OR REPLACE FUNCTION update_files_updated_at()
RETURNS TRIGGER AS $$
BEGIN
    NEW.updated_at = NOW();
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER files_updated_at_trigger
    BEFORE UPDATE ON files
    FOR EACH ROW
    EXECUTE FUNCTION update_files_updated_at();

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2024-12-27-000002_create_documents/up.sql
-- --------------------------------------------------------------------------
-- 创建文档元数据表
-- 文档ID结构: 文档uuid_用户id的hash_文档创建时间戳
-- 文档与文件是 N:1 的关系，每个文档都是对文件的引用

-- 文档类型枚举 (描述文档内容类型)
CREATE TYPE document_type AS ENUM (
    'image',          -- 图片
    'video',          -- 视频
    'audio',          -- 音频
    'gif',            -- GIF动图
    'pdf',            -- PDF文档
    'word',           -- Word文档
    'excel',          -- Excel表格
    'powerpoint',     -- PPT演示
    'text',           -- 文本文件
    'archive',        -- 压缩包
    'other'           -- 其他
);

-- 文档元数据表
CREATE TABLE documents (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    
    -- 文档ID (按照规范格式: 文档uuid_用户哈希_创建时间戳)
    document_id VARCHAR(200) NOT NULL UNIQUE,
    
    -- 关联的文件ID (外键引用)
    file_id UUID NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    
    -- 文件解密密钥 (加密存储，客户端上传时提供)
    -- 如果文件不需要加密，此字段为空
    decrypt_key VARCHAR(500),
    
    -- 文档类型
    doc_type document_type NOT NULL DEFAULT 'other',
    
    -- 文档创建者
    creator_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    
    -- 元数据 (JSON格式，可存储缩略图URL、尺寸、时长等)
    metadata JSONB,
    
    -- 描述信息
    description TEXT,
    
    -- 时间戳
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    
    -- 软删除
    deleted_at TIMESTAMPTZ
);

-- 索引
CREATE INDEX idx_documents_tenant_id ON documents(tenant_id);
CREATE INDEX idx_documents_document_id ON documents(document_id);
CREATE INDEX idx_documents_file_id ON documents(file_id);
CREATE INDEX idx_documents_creator_id ON documents(creator_id);
CREATE INDEX idx_documents_doc_type ON documents(doc_type);
CREATE INDEX idx_documents_created_at ON documents(created_at);
CREATE INDEX idx_documents_deleted_at ON documents(deleted_at) WHERE deleted_at IS NULL;

-- 更新时间触发器
CREATE OR REPLACE FUNCTION update_documents_updated_at()
RETURNS TRIGGER AS $$
BEGIN
    NEW.updated_at = NOW();
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER documents_updated_at_trigger
    BEFORE UPDATE ON documents
    FOR EACH ROW
    EXECUTE FUNCTION update_documents_updated_at();

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-01-06-000001_create_audit_logs/up.sql
-- --------------------------------------------------------------------------
CREATE TABLE audit_logs (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL,
    platform_id VARCHAR(50),
    user_id UUID NOT NULL,
    action VARCHAR(50) NOT NULL,
    resource_type VARCHAR(50) NOT NULL,
    resource_id VARCHAR(100),
    success BOOLEAN NOT NULL,
    ip_address VARCHAR(50),
    user_agent TEXT,
    details JSONB,
    error_message TEXT,
    created_at TIMESTAMPTZ DEFAULT NOW() NOT NULL
);

CREATE INDEX idx_audit_logs_tenant_id ON audit_logs(tenant_id);
CREATE INDEX idx_audit_logs_user_id ON audit_logs(user_id);
CREATE INDEX idx_audit_logs_created_at ON audit_logs(created_at);

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-02-11-000001_create_channel_join_requests/up.sql
-- --------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS channel_join_requests (
    channel_id BIGINT NOT NULL,
    user_id BIGINT NOT NULL,
    requested_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (channel_id, user_id)
);

CREATE INDEX IF NOT EXISTS idx_channel_join_requests_channel_id
    ON channel_join_requests (channel_id);

CREATE INDEX IF NOT EXISTS idx_channel_join_requests_requested_at
    ON channel_join_requests (requested_at);

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-02-12-000001_create_matchmaking/up.sql
-- --------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS matchmaking (
    id BIGSERIAL PRIMARY KEY,
    title VARCHAR(255) NOT NULL,
    game VARCHAR(100) NOT NULL,
    mode VARCHAR(100),
    rank VARCHAR(100),
    start_time TIMESTAMPTZ,
    total_seats INTEGER NOT NULL CHECK (total_seats >= 1),
    filled_seats INTEGER NOT NULL DEFAULT 1 CHECK (filled_seats >= 0),
    chat_id BIGINT NOT NULL,
    message_id BIGINT NOT NULL,
    status VARCHAR(32) NOT NULL DEFAULT 'waiting',
    creator_id BIGINT NOT NULL,
    template_id BIGINT,
    metadata JSONB,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (chat_id, message_id)
);

CREATE INDEX IF NOT EXISTS idx_matchmaking_chat_id ON matchmaking (chat_id);
CREATE INDEX IF NOT EXISTS idx_matchmaking_creator_id ON matchmaking (creator_id);
CREATE INDEX IF NOT EXISTS idx_matchmaking_status ON matchmaking (status);
CREATE INDEX IF NOT EXISTS idx_matchmaking_game ON matchmaking (game);
CREATE INDEX IF NOT EXISTS idx_matchmaking_start_time ON matchmaking (start_time);
CREATE INDEX IF NOT EXISTS idx_matchmaking_updated_at ON matchmaking (updated_at DESC);

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-02-12-000002_create_chat_channel_core/up.sql
-- --------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS chats (
    id BIGSERIAL PRIMARY KEY,
    title VARCHAR(255) NOT NULL,
    chat_type VARCHAR(32) NOT NULL DEFAULT 'private',
    photo_id VARCHAR(255),
    about TEXT,
    creator_id BIGINT NOT NULL,
    participant_count INTEGER NOT NULL DEFAULT 0,
    max_participants INTEGER NOT NULL DEFAULT 200,
    admin_rights_default BIGINT NOT NULL DEFAULT 0,
    banned_rights_default BIGINT NOT NULL DEFAULT 0,
    pts BIGINT NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_chats_creator_id ON chats (creator_id);
CREATE INDEX IF NOT EXISTS idx_chats_deleted_at ON chats (deleted_at);

CREATE TABLE IF NOT EXISTS chat_participants (
    chat_id BIGINT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    user_id BIGINT NOT NULL,
    role VARCHAR(32) NOT NULL DEFAULT 'member',
    admin_rights BIGINT NOT NULL DEFAULT 0,
    banned_rights BIGINT NOT NULL DEFAULT 0,
    inviter_id BIGINT,
    joined_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (chat_id, user_id)
);

CREATE INDEX IF NOT EXISTS idx_chat_participants_user_id ON chat_participants (user_id);
CREATE INDEX IF NOT EXISTS idx_chat_participants_role ON chat_participants (role);

CREATE TABLE IF NOT EXISTS channels (
    id BIGSERIAL PRIMARY KEY,
    title VARCHAR(255) NOT NULL,
    channel_type VARCHAR(32) NOT NULL,
    username VARCHAR(64),
    photo_id VARCHAR(255),
    about TEXT,
    creator_id BIGINT NOT NULL,
    participant_count INTEGER NOT NULL DEFAULT 0,
    pts BIGINT NOT NULL DEFAULT 0,
    slowmode_seconds INTEGER NOT NULL DEFAULT 0,
    forum_enabled BOOLEAN NOT NULL DEFAULT FALSE,
    antispam_enabled BOOLEAN NOT NULL DEFAULT FALSE,
    join_request_required BOOLEAN NOT NULL DEFAULT FALSE,
    invite_link VARCHAR(255),
    admin_rights_default BIGINT NOT NULL DEFAULT 0,
    banned_rights_default BIGINT NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_channels_username_active
    ON channels (LOWER(username))
    WHERE username IS NOT NULL AND deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS idx_channels_creator_id ON channels (creator_id);
CREATE INDEX IF NOT EXISTS idx_channels_deleted_at ON channels (deleted_at);
CREATE INDEX IF NOT EXISTS idx_channels_forum_enabled ON channels (forum_enabled);

CREATE TABLE IF NOT EXISTS channel_participants (
    channel_id BIGINT NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    user_id BIGINT NOT NULL,
    role VARCHAR(32) NOT NULL DEFAULT 'subscriber',
    admin_rights BIGINT NOT NULL DEFAULT 0,
    banned_rights BIGINT NOT NULL DEFAULT 0,
    inviter_id BIGINT,
    joined_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    banned_until TIMESTAMPTZ,
    PRIMARY KEY (channel_id, user_id)
);

CREATE INDEX IF NOT EXISTS idx_channel_participants_user_id ON channel_participants (user_id);
CREATE INDEX IF NOT EXISTS idx_channel_participants_role ON channel_participants (role);

CREATE TABLE IF NOT EXISTS forum_topics (
    id BIGSERIAL PRIMARY KEY,
    channel_id BIGINT NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    title VARCHAR(255) NOT NULL,
    icon_color INTEGER,
    icon_emoji_id BIGINT,
    creator_id BIGINT NOT NULL,
    pinned BOOLEAN NOT NULL DEFAULT FALSE,
    closed BOOLEAN NOT NULL DEFAULT FALSE,
    message_count BIGINT NOT NULL DEFAULT 0,
    last_message_id BIGINT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_forum_topics_channel_id ON forum_topics (channel_id);
CREATE INDEX IF NOT EXISTS idx_forum_topics_channel_order ON forum_topics (channel_id, id);

-- --------------------------------------------------------------------------
-- Dialogs: 用户会话/对话列表（支持多租户隔离）
-- --------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS dialogs (
    app_id              BIGINT NOT NULL,
    peer_type           INTEGER NOT NULL,
    peer_id             BIGINT NOT NULL,
    top_message         BIGINT NOT NULL DEFAULT 0,
    read_inbox_max      BIGINT NOT NULL DEFAULT 0,
    read_outbox_max     BIGINT NOT NULL DEFAULT 0,
    unread_count        BIGINT NOT NULL DEFAULT 0,
    unread_mentions     BIGINT NOT NULL DEFAULT 0,
    unread_reactions    BIGINT NOT NULL DEFAULT 0,
    pts                 BIGINT NOT NULL DEFAULT 0,
    folder_id           BIGINT NOT NULL DEFAULT 0,
    ttl_period          INTEGER,
    has_draft           INTEGER NOT NULL DEFAULT 0,
    pinned_order        BIGINT NOT NULL DEFAULT 0,
    is_pinned           INTEGER NOT NULL DEFAULT 0,
    is_unread_mark      INTEGER NOT NULL DEFAULT 0,
    notify_mute_until   BIGINT,
    notify_settings     BYTEA,
    updated_at          BIGINT NOT NULL DEFAULT 0,
    PRIMARY KEY (app_id, peer_type, peer_id)
);

CREATE INDEX IF NOT EXISTS idx_dialogs_app_id_folder ON dialogs(app_id, folder_id, pinned_order DESC, updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_dialogs_app_id_updated ON dialogs(app_id, updated_at DESC);

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-02-12-000003_create_protocol_messages/up.sql
-- --------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS protocol_messages (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL,
    sender_id UUID NOT NULL,
    message_type VARCHAR(64) NOT NULL,
    target_type VARCHAR(64) NOT NULL,
    target_id VARCHAR(255),
    content TEXT NOT NULL,
    metadata JSONB,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_protocol_messages_sender_id ON protocol_messages(sender_id);
CREATE INDEX IF NOT EXISTS idx_protocol_messages_target ON protocol_messages(target_type, target_id);
CREATE INDEX IF NOT EXISTS idx_protocol_messages_created_at ON protocol_messages(created_at DESC);

CREATE TABLE IF NOT EXISTS protocol_offline_messages (
    id UUID PRIMARY KEY,
    target_user_id UUID NOT NULL,
    payload JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_protocol_offline_messages_target_user_id
    ON protocol_offline_messages(target_user_id);

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-02-14-000004_create_user_contacts/up.sql
-- --------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS user_contacts (
    owner_user_id BIGINT NOT NULL,
    contact_user_id BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (owner_user_id, contact_user_id)
);

CREATE INDEX IF NOT EXISTS idx_user_contacts_contact_user_id
    ON user_contacts (contact_user_id);

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-02-14-000005_create_user_privacy_blocklists/up.sql
-- --------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS user_blocked_users (
    owner_user_id BIGINT NOT NULL,
    blocked_user_id BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (owner_user_id, blocked_user_id)
);

CREATE INDEX IF NOT EXISTS idx_user_blocked_users_blocked_user_id
    ON user_blocked_users (blocked_user_id);

CREATE TABLE IF NOT EXISTS user_privacy_rules (
    owner_user_id BIGINT NOT NULL,
    privacy_key VARCHAR(64) NOT NULL,
    rule_order INT NOT NULL,
    rule_variant VARCHAR(64) NOT NULL,
    user_ids_json TEXT NULL,
    chat_ids_json TEXT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (owner_user_id, privacy_key, rule_order)
);

CREATE INDEX IF NOT EXISTS idx_user_privacy_rules_owner_key
    ON user_privacy_rules (owner_user_id, privacy_key);

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-02-16-000006_create_moderation_reports/up.sql
-- --------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS moderation_reports (
    id BIGSERIAL PRIMARY KEY,
    tenant_id UUID NOT NULL,
    reporter_user_id BIGINT,
    target_type VARCHAR(64) NOT NULL,
    target_id VARCHAR(255),
    reason TEXT,
    details JSONB,
    status VARCHAR(32) NOT NULL DEFAULT 'open',
    reviewed_by VARCHAR(64),
    review_reason TEXT,
    reviewed_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_moderation_reports_tenant_created
    ON moderation_reports (tenant_id, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_moderation_reports_tenant_status
    ON moderation_reports (tenant_id, status);
CREATE INDEX IF NOT EXISTS idx_moderation_reports_tenant_target
    ON moderation_reports (tenant_id, target_type, target_id);
CREATE INDEX IF NOT EXISTS idx_moderation_reports_tenant_reporter
    ON moderation_reports (tenant_id, reporter_user_id);

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-02-16-000007_create_moderation_keywords/up.sql
-- --------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS moderation_keywords (
    id BIGSERIAL PRIMARY KEY,
    tenant_id UUID NOT NULL,
    keyword VARCHAR(255) NOT NULL,
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    version BIGINT NOT NULL DEFAULT 1,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_moderation_keywords_tenant
    ON moderation_keywords (tenant_id);
CREATE INDEX IF NOT EXISTS idx_moderation_keywords_tenant_enabled
    ON moderation_keywords (tenant_id, enabled);
CREATE UNIQUE INDEX IF NOT EXISTS idx_moderation_keywords_tenant_keyword_lower
    ON moderation_keywords (tenant_id, LOWER(keyword));

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-02-16-000008_create_matchmaking_templates/up.sql
-- --------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS matchmaking_templates (
    id BIGSERIAL PRIMARY KEY,
    title VARCHAR(255) NOT NULL,
    game VARCHAR(100) NOT NULL,
    mode VARCHAR(100),
    rank VARCHAR(100),
    total_seats INTEGER NOT NULL,
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    source_matchmaking_id BIGINT,
    metadata JSONB,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_matchmaking_templates_enabled
    ON matchmaking_templates (enabled);
CREATE INDEX IF NOT EXISTS idx_matchmaking_templates_game
    ON matchmaking_templates (game);

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-03-03-000009_add_files_encryption_key/up.sql
-- --------------------------------------------------------------------------
ALTER TABLE files
ADD COLUMN IF NOT EXISTS encryption_key TEXT;

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-06-01-000001_add_file_media_metadata/up.sql
-- --------------------------------------------------------------------------

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-03-04-000010_seed_system_management/up.sql
-- --------------------------------------------------------------------------
-- Seed system management menus (global tenant: NULL)
INSERT INTO routers (
    tenant_id,
    parent_id,
    path,
    name,
    component,
    redirect,
    title,
    icon,
    order_no,
    status
)
SELECT
    NULL,
    0,
    '/system',
    'System',
    'BasicLayout',
    '/system/permissions',
    '系统管理',
    'lucide:settings',
    2,
    1
WHERE NOT EXISTS (
    SELECT 1
    FROM routers
    WHERE tenant_id IS NULL
      AND parent_id = 0
      AND path = '/system'
      AND deleted_at IS NULL
);

INSERT INTO routers (
    tenant_id,
    parent_id,
    path,
    name,
    component,
    title,
    icon,
    order_no,
    status
)
SELECT
    NULL,
    parent.id,
    'permissions',
    'SystemPermissions',
    '/admin/permissions/index',
    '权限管理',
    'lucide:shield-check',
    1,
    1
FROM (
    SELECT id
    FROM routers
    WHERE tenant_id IS NULL
      AND parent_id = 0
      AND path = '/system'
      AND deleted_at IS NULL
    ORDER BY id
    LIMIT 1
) AS parent
WHERE NOT EXISTS (
    SELECT 1
    FROM routers
    WHERE tenant_id IS NULL
      AND name = 'SystemPermissions'
      AND deleted_at IS NULL
);

INSERT INTO routers (
    tenant_id,
    parent_id,
    path,
    name,
    component,
    title,
    icon,
    order_no,
    status
)
SELECT
    NULL,
    parent.id,
    'menus',
    'SystemMenus',
    '/system/menus/index',
    '菜单管理',
    'lucide:menu-square',
    2,
    1
FROM (
    SELECT id
    FROM routers
    WHERE tenant_id IS NULL
      AND parent_id = 0
      AND path = '/system'
      AND deleted_at IS NULL
    ORDER BY id
    LIMIT 1
) AS parent
WHERE NOT EXISTS (
    SELECT 1
    FROM routers
    WHERE tenant_id IS NULL
      AND name = 'SystemMenus'
      AND deleted_at IS NULL
);

INSERT INTO routers (
    tenant_id,
    parent_id,
    path,
    name,
    component,
    title,
    icon,
    order_no,
    status
)
SELECT
    NULL,
    parent.id,
    'admins',
    'SystemAdmins',
    '/system/admins/index',
    '管理员管理',
    'lucide:user-cog',
    3,
    1
FROM (
    SELECT id
    FROM routers
    WHERE tenant_id IS NULL
      AND parent_id = 0
      AND path = '/system'
      AND deleted_at IS NULL
    ORDER BY id
    LIMIT 1
) AS parent
WHERE NOT EXISTS (
    SELECT 1
    FROM routers
    WHERE tenant_id IS NULL
      AND name = 'SystemAdmins'
      AND deleted_at IS NULL
);

-- Seed Casbin policies for admin role in default domain
INSERT INTO casbin_rule (ptype, v0, v1, v2, v3)
SELECT 'p', 'admin', 'default', '/api/v1/menu/**', 'manage'
WHERE NOT EXISTS (
    SELECT 1
    FROM casbin_rule
    WHERE ptype = 'p'
      AND v0 = 'admin'
      AND v1 = 'default'
      AND v2 = '/api/v1/menu/**'
      AND v3 = 'manage'
);

INSERT INTO casbin_rule (ptype, v0, v1, v2, v3)
SELECT 'p', 'admin', 'default', '/api/v1/permissions/**', 'manage'
WHERE NOT EXISTS (
    SELECT 1
    FROM casbin_rule
    WHERE ptype = 'p'
      AND v0 = 'admin'
      AND v1 = 'default'
      AND v2 = '/api/v1/permissions/**'
      AND v3 = 'manage'
);

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-03-21-000011_create_protocol_id_allocator/up.sql
-- --------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS protocol_id_allocators (
    peer_type VARCHAR(32) PRIMARY KEY,
    next_id BIGINT NOT NULL,
    min_id BIGINT NOT NULL,
    max_id BIGINT NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT chk_protocol_id_allocator_bounds CHECK (min_id <= next_id AND next_id <= max_id + 1)
);

CREATE TABLE IF NOT EXISTS protocol_user_id_mappings (
    user_uuid UUID PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    protocol_user_id BIGINT NOT NULL UNIQUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT chk_protocol_user_id_range CHECK (protocol_user_id BETWEEN 1 AND 1099511627775)
);

INSERT INTO protocol_id_allocators (peer_type, next_id, min_id, max_id, updated_at)
VALUES
    ('user', 1, 1, 1099511627775, NOW()),
    ('chat', 1, 1, 999999999999, NOW()),
    ('channel', 1, 1, 997852516352, NOW()),
    ('secret_chat', -2147483648, -2147483648, 2147483647, NOW())
ON CONFLICT (peer_type) DO NOTHING;

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-04-09-000012_add_app_id_isolation/up.sql
-- --------------------------------------------------------------------------
-- ============================================================================
-- Migration: add_app_id_isolation
-- Purpose: Add app_id column to all IM tables for multi-tenant data isolation
-- Date: 2026-04-09
-- ============================================================================

-- ============================================================================
-- 1. Create tenant_app_id_mappings bridge table
-- ============================================================================
CREATE TABLE IF NOT EXISTS tenant_app_id_mappings (
    tenant_id   UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    app_id      BIGINT NOT NULL,
    label       VARCHAR(128),
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tenant_id, app_id)
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_tam_app_id ON tenant_app_id_mappings(app_id);

-- ============================================================================
-- 2. Rebuild protocol_id_allocators with (app_id, peer_type) as PK
-- ============================================================================
DO $$ BEGIN
    -- Only rebuild if app_id column doesn't exist yet
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='protocol_id_allocators' AND column_name='app_id') THEN
        -- Backup existing data
        CREATE TABLE protocol_id_allocators_backup AS SELECT * FROM protocol_id_allocators;
        DROP TABLE protocol_id_allocators;
        CREATE TABLE protocol_id_allocators (
            app_id      BIGINT NOT NULL DEFAULT 0,
            peer_type   VARCHAR(32) NOT NULL,
            next_id     BIGINT NOT NULL,
            min_id      BIGINT NOT NULL,
            max_id      BIGINT NOT NULL,
            updated_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
            CONSTRAINT chk_protocol_id_allocator_bounds CHECK (min_id <= next_id AND next_id <= max_id + 1),
            PRIMARY KEY (app_id, peer_type)
        );
        INSERT INTO protocol_id_allocators (app_id, peer_type, next_id, min_id, max_id, updated_at)
        SELECT 0, peer_type, next_id, min_id, max_id, updated_at
        FROM protocol_id_allocators_backup;
        DROP TABLE protocol_id_allocators_backup;
    END IF;
END $$;

-- ============================================================================
-- 3. Modify protocol_user_id_mappings: add app_id, change PK and UNIQUE
-- ============================================================================
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='protocol_user_id_mappings' AND column_name='app_id') THEN
        ALTER TABLE protocol_user_id_mappings ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0;
        ALTER TABLE protocol_user_id_mappings DROP CONSTRAINT IF EXISTS protocol_user_id_mappings_protocol_user_id_key;
        ALTER TABLE protocol_user_id_mappings DROP CONSTRAINT IF EXISTS protocol_user_id_mappings_pkey;
        ALTER TABLE protocol_user_id_mappings ADD PRIMARY KEY (app_id, user_uuid);
        ALTER TABLE protocol_user_id_mappings ADD CONSTRAINT uq_protocol_user_id_per_app UNIQUE (app_id, protocol_user_id);
    END IF;
END $$;

-- ============================================================================
-- 4. Add app_id to chats
-- ============================================================================
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='chats' AND column_name='app_id') THEN
        ALTER TABLE chats ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0;
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS idx_chats_app_id ON chats (app_id);
CREATE INDEX IF NOT EXISTS idx_chats_app_id_creator ON chats (app_id, creator_id);

-- ============================================================================
-- 5. Add app_id to chat_participants (rebuild PK)
-- ============================================================================
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='chat_participants' AND column_name='app_id') THEN
        ALTER TABLE chat_participants ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0;
        ALTER TABLE chat_participants DROP CONSTRAINT IF EXISTS chat_participants_pkey;
        ALTER TABLE chat_participants ADD PRIMARY KEY (app_id, chat_id, user_id);
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS idx_chat_participants_app_user ON chat_participants (app_id, user_id);

-- ============================================================================
-- 6. Add app_id to channels + fix username unique index
-- ============================================================================
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='channels' AND column_name='app_id') THEN
        ALTER TABLE channels ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0;
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS idx_channels_app_id ON channels (app_id);

-- Fix username unique constraint: scope by app_id
DROP INDEX IF EXISTS idx_channels_username_active;
CREATE UNIQUE INDEX IF NOT EXISTS idx_channels_username_active
    ON channels (app_id, LOWER(username))
    WHERE username IS NOT NULL AND deleted_at IS NULL;

-- ============================================================================
-- 7. Add app_id to channel_participants (rebuild PK)
-- ============================================================================
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='channel_participants' AND column_name='app_id') THEN
        ALTER TABLE channel_participants ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0;
        ALTER TABLE channel_participants DROP CONSTRAINT IF EXISTS channel_participants_pkey;
        ALTER TABLE channel_participants ADD PRIMARY KEY (app_id, channel_id, user_id);
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS idx_channel_participants_app_user ON channel_participants (app_id, user_id);

-- ============================================================================
-- 8. Add app_id to channel_join_requests (rebuild PK)
-- ============================================================================
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='channel_join_requests' AND column_name='app_id') THEN
        ALTER TABLE channel_join_requests ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0;
        ALTER TABLE channel_join_requests DROP CONSTRAINT IF EXISTS channel_join_requests_pkey;
        ALTER TABLE channel_join_requests ADD PRIMARY KEY (app_id, channel_id, user_id);
    END IF;
END $$;

-- ============================================================================
-- 9. Add app_id to forum_topics
-- ============================================================================
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='forum_topics' AND column_name='app_id') THEN
        ALTER TABLE forum_topics ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0;
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS idx_forum_topics_app_channel ON forum_topics (app_id, channel_id);

-- ============================================================================
-- 10. Add app_id to user_contacts (rebuild PK)
-- ============================================================================
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='user_contacts' AND column_name='app_id') THEN
        ALTER TABLE user_contacts ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0;
        ALTER TABLE user_contacts DROP CONSTRAINT IF EXISTS user_contacts_pkey;
        ALTER TABLE user_contacts ADD PRIMARY KEY (app_id, owner_user_id, contact_user_id);
    END IF;
END $$;

-- ============================================================================
-- 11. Add app_id to user_blocked_users (rebuild PK)
-- ============================================================================
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='user_blocked_users' AND column_name='app_id') THEN
        ALTER TABLE user_blocked_users ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0;
        ALTER TABLE user_blocked_users DROP CONSTRAINT IF EXISTS user_blocked_users_pkey;
        ALTER TABLE user_blocked_users ADD PRIMARY KEY (app_id, owner_user_id, blocked_user_id);
    END IF;
END $$;

-- ============================================================================
-- 12. Add app_id to user_privacy_rules (rebuild PK)
-- ============================================================================
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='user_privacy_rules' AND column_name='app_id') THEN
        ALTER TABLE user_privacy_rules ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0;
        ALTER TABLE user_privacy_rules DROP CONSTRAINT IF EXISTS user_privacy_rules_pkey;
        ALTER TABLE user_privacy_rules ADD PRIMARY KEY (app_id, owner_user_id, privacy_key, rule_order);
    END IF;
END $$;

-- ============================================================================
-- 13. Add app_id to protocol_offline_messages
-- ============================================================================
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='protocol_offline_messages' AND column_name='app_id') THEN
        ALTER TABLE protocol_offline_messages ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0;
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS idx_protocol_offline_msg_app ON protocol_offline_messages (app_id, target_user_id);

-- ============================================================================
-- 14. Add app_id to matchmaking
-- ============================================================================
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='matchmaking' AND column_name='app_id') THEN
        ALTER TABLE matchmaking ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0;
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS idx_matchmaking_app_id ON matchmaking (app_id);

-- ============================================================================
-- 15. Add app_id to matchmaking_templates
-- ============================================================================
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='matchmaking_templates' AND column_name='app_id') THEN
        ALTER TABLE matchmaking_templates ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0;
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS idx_matchmaking_templates_app_id ON matchmaking_templates (app_id);

-- ============================================================================
-- 16. Add app_id to casbin_rule
-- ============================================================================
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='casbin_rule' AND column_name='app_id') THEN
        ALTER TABLE casbin_rule ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0;
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS idx_casbin_rule_app_id ON casbin_rule (app_id);

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-04-09-000013_create_admin_logs/up.sql
-- --------------------------------------------------------------------------
-- 管理操作日志表
-- 记录频道/群组的管理员操作（封禁、修改权限、删除消息等）
CREATE TABLE IF NOT EXISTS admin_logs (
    id BIGSERIAL PRIMARY KEY,
    app_id BIGINT NOT NULL DEFAULT 0,
    peer_id BIGINT NOT NULL,
    peer_type VARCHAR(20) NOT NULL,
    admin_id BIGINT NOT NULL,
    action VARCHAR(100) NOT NULL,
    action_data JSONB,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_admin_logs_app_peer ON admin_logs(app_id, peer_id, peer_type);
CREATE INDEX IF NOT EXISTS idx_admin_logs_created_at ON admin_logs(created_at);

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-04-10-000014_add_app_id_to_files_documents/up.sql
-- --------------------------------------------------------------------------
-- ============================================================================
-- Migration: add_app_id_to_files_documents
-- Purpose: Add app_id column to files and documents tables for multi-tenant isolation
-- Date: 2026-04-10
-- ============================================================================

-- 1. Add app_id to files table
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='files' AND column_name='app_id') THEN
        ALTER TABLE files ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0;
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS idx_files_app_id ON files(app_id);
CREATE INDEX IF NOT EXISTS idx_files_app_id_md5 ON files(app_id, md5_hash) WHERE deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS idx_files_app_id_uploader ON files(app_id, uploader_id);

-- 2. Add app_id to documents table
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='documents' AND column_name='app_id') THEN
        ALTER TABLE documents ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0;
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS idx_documents_app_id ON documents(app_id);
CREATE INDEX IF NOT EXISTS idx_documents_app_id_creator ON documents(app_id, creator_id);

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-06-01-000001_add_file_media_metadata/up.sql
-- --------------------------------------------------------------------------
ALTER TABLE files ADD COLUMN IF NOT EXISTS media_role VARCHAR(32);
ALTER TABLE files ADD COLUMN IF NOT EXISTS relation_flags INTEGER;
ALTER TABLE files ADD COLUMN IF NOT EXISTS variant_type VARCHAR(64);
ALTER TABLE files ADD COLUMN IF NOT EXISTS variant_param_hash BIGINT;
ALTER TABLE files ADD COLUMN IF NOT EXISTS source_uuid VARCHAR(64);
ALTER TABLE files ADD COLUMN IF NOT EXISTS source_file_id VARCHAR(256);
ALTER TABLE files ADD COLUMN IF NOT EXISTS cover_file_id VARCHAR(256);
ALTER TABLE files ADD COLUMN IF NOT EXISTS cover_params_json TEXT;
ALTER TABLE files ADD COLUMN IF NOT EXISTS media_metadata_json TEXT;
ALTER TABLE files ADD COLUMN IF NOT EXISTS processing_status VARCHAR(32);
ALTER TABLE files ADD COLUMN IF NOT EXISTS processing_error_json TEXT;

CREATE INDEX IF NOT EXISTS idx_files_app_media_role ON files(app_id, media_role);
CREATE INDEX IF NOT EXISTS idx_files_app_source_uuid ON files(app_id, source_uuid);
CREATE INDEX IF NOT EXISTS idx_files_app_cover_file_id ON files(app_id, cover_file_id);
CREATE INDEX IF NOT EXISTS idx_files_app_source_file_id ON files(app_id, source_file_id);

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-04-10-000015_remove_tenant_id_from_files_documents/up.sql
-- --------------------------------------------------------------------------
-- Remove tenant_id from files table (app_id is now the data isolation key)
DO $$ BEGIN
    IF EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='files' AND column_name='tenant_id') THEN
        ALTER TABLE files DROP COLUMN tenant_id;
    END IF;
END $$;

-- Remove tenant_id from documents table (app_id is now the data isolation key)
DO $$ BEGIN
    IF EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='documents' AND column_name='tenant_id') THEN
        ALTER TABLE documents DROP COLUMN tenant_id;
    END IF;
END $$;

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-04-10-000016_add_app_id_to_messages/up.sql
-- --------------------------------------------------------------------------
-- ============================================================================
-- Migration: add_app_id_to_messages
-- Purpose: Add app_id column to messages and protocol_messages tables
-- ============================================================================

-- 1. messages 表添加 app_id
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='messages' AND column_name='app_id') THEN
        ALTER TABLE messages ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0;
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS idx_messages_app_id ON messages(app_id);
CREATE INDEX IF NOT EXISTS idx_messages_app_id_sender ON messages(app_id, sender_id);

-- 2. protocol_messages 表添加 app_id
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='protocol_messages' AND column_name='app_id') THEN
        ALTER TABLE protocol_messages ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0;
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS idx_protocol_messages_app_id ON protocol_messages(app_id);
CREATE INDEX IF NOT EXISTS idx_protocol_messages_app_id_sender ON protocol_messages(app_id, sender_id);

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-04-10-000017_remove_tenant_id_from_messages/up.sql
-- --------------------------------------------------------------------------
-- Phase 3: Remove tenant_id from messages and protocol_messages
-- Prerequisite: Phase 2 (app_id added) must be complete

-- Drop indexes that reference tenant_id (if any)
DROP INDEX IF EXISTS idx_messages_tenant_id;
DROP INDEX IF EXISTS idx_protocol_messages_tenant_id;

-- Remove tenant_id column from messages
DO $$ BEGIN
    IF EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='messages' AND column_name='tenant_id') THEN
        ALTER TABLE messages DROP COLUMN tenant_id;
    END IF;
END $$;

-- Remove tenant_id column from protocol_messages
DO $$ BEGIN
    IF EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='protocol_messages' AND column_name='tenant_id') THEN
        ALTER TABLE protocol_messages DROP COLUMN tenant_id;
    END IF;
END $$;

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-04-11-000018_create_updates_tables/up.sql
-- --------------------------------------------------------------------------
-- Updates 系统核心表（PTS/QTS/SEQ 消息同步）
-- 所有 partition_key 列使用 base64url 编码的 UpdatePartitionKey 紧凑二进制

-- 1) PTS 计数器
CREATE TABLE IF NOT EXISTS pts_counters (
    partition_key   VARCHAR(128) NOT NULL PRIMARY KEY,
    shard_id        INT NOT NULL DEFAULT 0,
    counter_value   BIGINT NOT NULL DEFAULT 0,
    client_last_pts BIGINT NOT NULL DEFAULT 0,
    client_last_date BIGINT NOT NULL DEFAULT 0,
    server_deleted_pts BIGINT NOT NULL DEFAULT 0,
    last_write_time  BIGINT NOT NULL DEFAULT 0,
    message_count    BIGINT NOT NULL DEFAULT 0,
    last_check_time  BIGINT NOT NULL DEFAULT 0,
    last_update_time BIGINT NOT NULL DEFAULT 0
);
CREATE INDEX idx_pts_shard ON pts_counters(shard_id);
CREATE INDEX idx_pts_last_check ON pts_counters(last_check_time);

-- 2) SEQ 计数器
CREATE TABLE IF NOT EXISTS seq_counters (
    partition_key    VARCHAR(128) NOT NULL PRIMARY KEY,
    shard_id         INT NOT NULL DEFAULT 0,
    counter_value    BIGINT NOT NULL DEFAULT 0,
    last_update_time BIGINT NOT NULL DEFAULT 0,
    last_cleanup_time BIGINT NOT NULL DEFAULT 0
);
CREATE INDEX idx_seq_shard ON seq_counters(shard_id);
CREATE INDEX idx_seq_last_cleanup ON seq_counters(last_cleanup_time);

-- 3) QTS 计数器
CREATE TABLE IF NOT EXISTS qts_counters (
    partition_key         VARCHAR(128) NOT NULL PRIMARY KEY,
    shard_id              INT NOT NULL DEFAULT 0,
    counter_value         BIGINT NOT NULL DEFAULT 0,
    client_last_qts       BIGINT NOT NULL DEFAULT 0,
    client_last_date      BIGINT NOT NULL DEFAULT 0,
    client_confirmed_max_qts BIGINT NOT NULL DEFAULT 0,
    server_deleted_qts    BIGINT NOT NULL DEFAULT 0,
    last_check_time       BIGINT NOT NULL DEFAULT 0,
    last_update_time      BIGINT NOT NULL DEFAULT 0
);
CREATE INDEX idx_qts_shard ON qts_counters(shard_id);
CREATE INDEX idx_qts_last_check ON qts_counters(last_check_time);

-- 4) PTS 消息日志
CREATE TABLE IF NOT EXISTS pts_messages (
    partition_key VARCHAR(128) NOT NULL,
    pts           BIGINT NOT NULL,
    app_id        BIGINT NOT NULL,
    user_id       BIGINT NOT NULL,
    device_id     BIGINT NOT NULL DEFAULT 0,
    seq           BIGINT NOT NULL DEFAULT 0,
    message_data  BYTEA NOT NULL,
    created_at    BIGINT NOT NULL,
    PRIMARY KEY (partition_key, pts)
);

-- 5) QTS 消息日志
CREATE TABLE IF NOT EXISTS qts_messages (
    partition_key VARCHAR(128) NOT NULL,
    qts           BIGINT NOT NULL,
    app_id        BIGINT NOT NULL,
    user_id       BIGINT NOT NULL,
    device_id     BIGINT NOT NULL DEFAULT 0,
    seq           BIGINT NOT NULL DEFAULT 0,
    message_data  BYTEA NOT NULL,
    created_at    BIGINT NOT NULL,
    PRIMARY KEY (partition_key, qts)
);

-- 6) 频道消息日志（channel PTS）
CREATE TABLE IF NOT EXISTS channel_pts_messages (
    partition_key VARCHAR(128) NOT NULL,
    pts           BIGINT NOT NULL,
    app_id        BIGINT NOT NULL,
    channel_id    BIGINT NOT NULL,
    device_id     BIGINT NOT NULL DEFAULT 0,
    seq           BIGINT NOT NULL DEFAULT 0,
    message_data  BYTEA NOT NULL,
    created_at    BIGINT NOT NULL,
    PRIMARY KEY (partition_key, pts)
);

-- 7) SEQ 投递队列（FIFO 暂存）
CREATE TABLE IF NOT EXISTS seq_queue (
    id            BIGSERIAL PRIMARY KEY,
    partition_key VARCHAR(128) NOT NULL,
    seq           BIGINT NOT NULL,
    app_id        BIGINT NOT NULL,
    user_id       BIGINT NOT NULL,
    device_id     BIGINT NOT NULL DEFAULT 0,
    message_data  BYTEA NOT NULL,
    expires_at    BIGINT NOT NULL,
    created_at    BIGINT NOT NULL
);

-- 8) 清理任务表
CREATE TABLE IF NOT EXISTS cleanup_tasks (
    id             VARCHAR(128) PRIMARY KEY,
    partition_key  VARCHAR(128) NOT NULL,
    task_type      VARCHAR(32) NOT NULL,
    status         VARCHAR(16) NOT NULL DEFAULT 'pending',
    confirmed_qts  BIGINT,
    retry_count    INT NOT NULL DEFAULT 0,
    next_retry_at  BIGINT,
    created_at     BIGINT NOT NULL,
    updated_at     BIGINT NOT NULL
);
CREATE INDEX idx_cleanup_status_created ON cleanup_tasks(status, created_at);

-- 9) 设备推送进度表
CREATE TABLE IF NOT EXISTS push_progress (
    partition_key VARCHAR(128) NOT NULL PRIMARY KEY,
    last_seq      BIGINT NOT NULL DEFAULT 0,
    updated_at    BIGINT NOT NULL
);

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-04-13-000019_protocol_message_use_protocol_user_id/up.sql
-- --------------------------------------------------------------------------
-- Migrate protocol message user references from UUID columns to protocol_user_id (BIGINT).
-- Keep old UUID columns during compatibility window.

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
        FROM information_schema.columns
        WHERE table_name = 'protocol_messages' AND column_name = 'sender_protocol_user_id'
    ) THEN
        ALTER TABLE protocol_messages
            ADD COLUMN sender_protocol_user_id BIGINT;
    END IF;
END
$$;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
        FROM information_schema.columns
        WHERE table_name = 'protocol_offline_messages' AND column_name = 'target_protocol_user_id'
    ) THEN
        ALTER TABLE protocol_offline_messages
            ADD COLUMN target_protocol_user_id BIGINT;
    END IF;
END
$$;

-- Backfill sender protocol user id from mapping table.
UPDATE protocol_messages pm
SET sender_protocol_user_id = pum.protocol_user_id
FROM protocol_user_id_mappings pum
WHERE pm.app_id = pum.app_id
  AND pm.sender_id = pum.user_uuid
  AND (pm.sender_protocol_user_id IS NULL OR pm.sender_protocol_user_id = 0);

-- Backfill offline target protocol user id from mapping table.
UPDATE protocol_offline_messages pom
SET target_protocol_user_id = pum.protocol_user_id
FROM protocol_user_id_mappings pum
WHERE pom.app_id = pum.app_id
  AND pom.target_user_id = pum.user_uuid
  AND (pom.target_protocol_user_id IS NULL OR pom.target_protocol_user_id = 0);

-- Backfill user target_id from UUID string to protocol_user_id string.
UPDATE protocol_messages pm
SET target_id = pum.protocol_user_id::text
FROM protocol_user_id_mappings pum
WHERE pm.target_type = 'user'
  AND pm.app_id = pum.app_id
  AND pm.target_id = pum.user_uuid::text;

UPDATE protocol_messages
SET sender_protocol_user_id = COALESCE(sender_protocol_user_id, 0);

UPDATE protocol_offline_messages
SET target_protocol_user_id = COALESCE(target_protocol_user_id, 0);

ALTER TABLE protocol_messages
    ALTER COLUMN sender_protocol_user_id SET DEFAULT 0,
    ALTER COLUMN sender_protocol_user_id SET NOT NULL;

ALTER TABLE protocol_offline_messages
    ALTER COLUMN target_protocol_user_id SET DEFAULT 0,
    ALTER COLUMN target_protocol_user_id SET NOT NULL;

CREATE INDEX IF NOT EXISTS idx_protocol_messages_app_sender_protocol_user
    ON protocol_messages (app_id, sender_protocol_user_id);

CREATE INDEX IF NOT EXISTS idx_protocol_offline_messages_app_target_protocol_user
    ON protocol_offline_messages (app_id, target_protocol_user_id);

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-04-13-000020_protocol_message_drop_uuid_user_columns/up.sql
-- --------------------------------------------------------------------------
-- Finalize protocol message user identity migration:
-- remove UUID-based user columns from protocol message tables.

-- Ensure protocol user id columns exist (for safety on partially migrated envs).
DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
        FROM information_schema.columns
        WHERE table_name = 'protocol_messages' AND column_name = 'sender_protocol_user_id'
    ) THEN
        ALTER TABLE protocol_messages
            ADD COLUMN sender_protocol_user_id BIGINT;
    END IF;
END
$$;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
        FROM information_schema.columns
        WHERE table_name = 'protocol_offline_messages' AND column_name = 'target_protocol_user_id'
    ) THEN
        ALTER TABLE protocol_offline_messages
            ADD COLUMN target_protocol_user_id BIGINT;
    END IF;
END
$$;

-- Backfill sender protocol user id from sender_id before dropping sender_id.
DO $$
BEGIN
    IF EXISTS (
        SELECT 1
        FROM information_schema.columns
        WHERE table_name = 'protocol_messages' AND column_name = 'sender_id'
    ) THEN
        UPDATE protocol_messages pm
        SET sender_protocol_user_id = pum.protocol_user_id
        FROM protocol_user_id_mappings pum
        WHERE pm.app_id = pum.app_id
          AND pm.sender_id = pum.user_uuid
          AND (pm.sender_protocol_user_id IS NULL OR pm.sender_protocol_user_id = 0);
    END IF;
END
$$;

-- Backfill offline target protocol user id from target_user_id before dropping target_user_id.
DO $$
BEGIN
    IF EXISTS (
        SELECT 1
        FROM information_schema.columns
        WHERE table_name = 'protocol_offline_messages' AND column_name = 'target_user_id'
    ) THEN
        UPDATE protocol_offline_messages pom
        SET target_protocol_user_id = pum.protocol_user_id
        FROM protocol_user_id_mappings pum
        WHERE pom.app_id = pum.app_id
          AND pom.target_user_id = pum.user_uuid
          AND (pom.target_protocol_user_id IS NULL OR pom.target_protocol_user_id = 0);
    END IF;
END
$$;

-- Normalize user target_id from UUID string to protocol_user_id string.
UPDATE protocol_messages pm
SET target_id = pum.protocol_user_id::text
FROM protocol_user_id_mappings pum
WHERE pm.target_type = 'user'
  AND pm.app_id = pum.app_id
  AND pm.target_id = pum.user_uuid::text;

UPDATE protocol_messages
SET sender_protocol_user_id = COALESCE(sender_protocol_user_id, 0);

UPDATE protocol_offline_messages
SET target_protocol_user_id = COALESCE(target_protocol_user_id, 0);

ALTER TABLE protocol_messages
    ALTER COLUMN sender_protocol_user_id SET DEFAULT 0,
    ALTER COLUMN sender_protocol_user_id SET NOT NULL;

ALTER TABLE protocol_offline_messages
    ALTER COLUMN target_protocol_user_id SET DEFAULT 0,
    ALTER COLUMN target_protocol_user_id SET NOT NULL;

DROP INDEX IF EXISTS idx_protocol_messages_sender_id;
DROP INDEX IF EXISTS idx_protocol_messages_app_id_sender;
DROP INDEX IF EXISTS idx_protocol_offline_messages_target_user_id;

DO $$
BEGIN
    IF EXISTS (
        SELECT 1
        FROM information_schema.columns
        WHERE table_name = 'protocol_messages' AND column_name = 'sender_id'
    ) THEN
        ALTER TABLE protocol_messages
            DROP COLUMN sender_id;
    END IF;
END
$$;

DO $$
BEGIN
    IF EXISTS (
        SELECT 1
        FROM information_schema.columns
        WHERE table_name = 'protocol_offline_messages' AND column_name = 'target_user_id'
    ) THEN
        ALTER TABLE protocol_offline_messages
            DROP COLUMN target_user_id;
    END IF;
END
$$;

CREATE INDEX IF NOT EXISTS idx_protocol_messages_app_sender_protocol_user
    ON protocol_messages (app_id, sender_protocol_user_id);

CREATE INDEX IF NOT EXISTS idx_protocol_offline_messages_app_target_protocol_user
    ON protocol_offline_messages (app_id, target_protocol_user_id);

-- --------------------------------------------------------------------------
-- SOURCE: backend/migrations/2026-04-14-000021_user_id_uuid_to_bigint/up.sql
-- --------------------------------------------------------------------------
-- Migrate business user identifiers from UUID to BIGINT.
-- This migration is intentionally conservative and keeps tenant UUID untouched.

BEGIN;

-- 0) Pre-drop FK constraints that reference users(id UUID).
ALTER TABLE IF EXISTS documents DROP CONSTRAINT IF EXISTS documents_creator_id_fkey;
ALTER TABLE IF EXISTS files DROP CONSTRAINT IF EXISTS files_uploader_id_fkey;
ALTER TABLE IF EXISTS messages DROP CONSTRAINT IF EXISTS messages_sender_id_fkey;
ALTER TABLE IF EXISTS message_deliveries DROP CONSTRAINT IF EXISTS message_deliveries_user_id_fkey;
ALTER TABLE IF EXISTS protocol_user_id_mappings DROP CONSTRAINT IF EXISTS protocol_user_id_mappings_user_uuid_fkey;

-- 1) Add new bigint id column for users and backfill from mapping table.
ALTER TABLE users ADD COLUMN IF NOT EXISTS new_id BIGINT;

WITH ranked_mapping AS (
    SELECT DISTINCT ON (m.user_uuid)
        m.user_uuid,
        m.protocol_user_id
    FROM protocol_user_id_mappings m
    ORDER BY m.user_uuid, (m.app_id = 0) DESC, m.updated_at DESC
)
UPDATE users u
SET new_id = rm.protocol_user_id
FROM ranked_mapping rm
WHERE u.id = rm.user_uuid
  AND u.new_id IS NULL;

-- 2) Allocate ids for users without mapping rows.
DO $$
DECLARE
    base_id BIGINT;
BEGIN
    SELECT COALESCE(MAX(val), 0)
    INTO base_id
    FROM (
        SELECT MAX(new_id) AS val FROM users
        UNION ALL
        SELECT MAX(protocol_user_id) AS val FROM protocol_user_id_mappings
    ) t;

    WITH missing AS (
        SELECT id,
               ROW_NUMBER() OVER (ORDER BY created_at, id) AS rn
        FROM users
        WHERE new_id IS NULL
    )
    UPDATE users u
    SET new_id = base_id + missing.rn
    FROM missing
    WHERE u.id = missing.id;
END $$;

ALTER TABLE users ALTER COLUMN new_id SET NOT NULL;

-- 3) Migrate all UUID user FK columns to BIGINT via temp columns.
ALTER TABLE documents ADD COLUMN IF NOT EXISTS creator_id_new BIGINT;
UPDATE documents d
SET creator_id_new = u.new_id
FROM users u
WHERE d.creator_id = u.id;
ALTER TABLE documents ALTER COLUMN creator_id_new SET NOT NULL;

ALTER TABLE files ADD COLUMN IF NOT EXISTS uploader_id_new BIGINT;
UPDATE files f
SET uploader_id_new = u.new_id
FROM users u
WHERE f.uploader_id = u.id;
ALTER TABLE files ALTER COLUMN uploader_id_new SET NOT NULL;

ALTER TABLE messages ADD COLUMN IF NOT EXISTS sender_id_new BIGINT;
UPDATE messages m
SET sender_id_new = u.new_id
FROM users u
WHERE m.sender_id = u.id;
ALTER TABLE messages ALTER COLUMN sender_id_new SET NOT NULL;

ALTER TABLE message_deliveries ADD COLUMN IF NOT EXISTS user_id_new BIGINT;
UPDATE message_deliveries md
SET user_id_new = u.new_id
FROM users u
WHERE md.user_id = u.id;
ALTER TABLE message_deliveries ALTER COLUMN user_id_new SET NOT NULL;

ALTER TABLE audit_logs ADD COLUMN IF NOT EXISTS user_id_new BIGINT;
UPDATE audit_logs al
SET user_id_new = u.new_id
FROM users u
WHERE al.user_id = u.id;
ALTER TABLE audit_logs ALTER COLUMN user_id_new SET NOT NULL;

-- 4) Switch users primary key UUID -> BIGINT.
ALTER TABLE users ALTER COLUMN id DROP DEFAULT;
ALTER TABLE users DROP CONSTRAINT IF EXISTS users_pkey;
ALTER TABLE users ALTER COLUMN id TYPE BIGINT USING new_id;
ALTER TABLE users ADD CONSTRAINT users_pkey PRIMARY KEY (id);
ALTER TABLE users DROP COLUMN new_id;

-- 5) Swap temp FK columns into final names.
ALTER TABLE documents DROP COLUMN creator_id;
ALTER TABLE documents RENAME COLUMN creator_id_new TO creator_id;

ALTER TABLE files DROP COLUMN uploader_id;
ALTER TABLE files RENAME COLUMN uploader_id_new TO uploader_id;

ALTER TABLE messages DROP COLUMN sender_id;
ALTER TABLE messages RENAME COLUMN sender_id_new TO sender_id;

ALTER TABLE message_deliveries DROP COLUMN user_id;
ALTER TABLE message_deliveries RENAME COLUMN user_id_new TO user_id;

ALTER TABLE audit_logs DROP COLUMN user_id;
ALTER TABLE audit_logs RENAME COLUMN user_id_new TO user_id;

-- 6) Rebuild FK constraints to users(id BIGINT).
ALTER TABLE documents
    ADD CONSTRAINT documents_creator_id_fkey
    FOREIGN KEY (creator_id) REFERENCES users(id);

ALTER TABLE files
    ADD CONSTRAINT files_uploader_id_fkey
    FOREIGN KEY (uploader_id) REFERENCES users(id);

ALTER TABLE messages
    ADD CONSTRAINT messages_sender_id_fkey
    FOREIGN KEY (sender_id) REFERENCES users(id);

ALTER TABLE message_deliveries
    ADD CONSTRAINT message_deliveries_user_id_fkey
    FOREIGN KEY (user_id) REFERENCES users(id);

-- 7) Remove legacy mapping table.
DROP TABLE IF EXISTS protocol_user_id_mappings;

COMMIT;

-- --------------------------------------------------------------------------
-- 补充表：billing_quotas（schema.rs 定义但迁移链中缺失）
-- --------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS billing_quotas (
    app_id BIGINT PRIMARY KEY,
    message_per_minute BIGINT NOT NULL,
    upload_bytes_per_day BIGINT NOT NULL,
    supergroup_total BIGINT NOT NULL,
    disabled_features TEXT NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- --------------------------------------------------------------------------
-- 补充表：M2 商业管理后台运行时控制面
-- --------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS device_push_tokens (
    app_id BIGINT NOT NULL,
    user_id BIGINT NOT NULL,
    device_id BIGINT NOT NULL,
    token TEXT NOT NULL,
    platform TEXT NOT NULL,
    registered_at BIGINT NOT NULL DEFAULT 0,
    updated_at BIGINT NOT NULL DEFAULT 0,
    PRIMARY KEY (app_id, user_id, device_id)
);

CREATE TABLE IF NOT EXISTS auth_refresh_sessions (
    token_hash VARCHAR(128) PRIMARY KEY,
    tenant_id UUID NOT NULL,
    app_id BIGINT NOT NULL,
    user_id BIGINT NOT NULL,
    device_id BIGINT NOT NULL,
    protocol_session_id BIGINT NOT NULL,
    auth_session_id UUID NOT NULL,
    token_prefix VARCHAR(32) NOT NULL,
    client_ip VARCHAR(128),
    user_agent TEXT,
    platform_id VARCHAR(128),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    last_seen_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    expires_at TIMESTAMPTZ NOT NULL,
    revoked_at TIMESTAMPTZ
);
CREATE INDEX IF NOT EXISTS idx_auth_refresh_sessions_tenant_user
    ON auth_refresh_sessions (tenant_id, user_id);
CREATE INDEX IF NOT EXISTS idx_auth_refresh_sessions_last_seen
    ON auth_refresh_sessions (last_seen_at DESC);
CREATE INDEX IF NOT EXISTS idx_auth_refresh_sessions_active
    ON auth_refresh_sessions (expires_at, revoked_at);
CREATE UNIQUE INDEX IF NOT EXISTS idx_auth_refresh_sessions_app_auth
    ON auth_refresh_sessions (app_id, auth_session_id);
CREATE INDEX IF NOT EXISTS idx_auth_refresh_sessions_scope
    ON auth_refresh_sessions (
        tenant_id,
        app_id,
        user_id,
        device_id,
        protocol_session_id,
        auth_session_id
    );

CREATE TABLE IF NOT EXISTS admin_user_devices (
    app_id BIGINT NOT NULL,
    user_id BIGINT NOT NULL,
    tenant_id UUID NOT NULL,
    device_id BIGINT NOT NULL,
    platform VARCHAR(64) NOT NULL,
    status VARCHAR(32) NOT NULL DEFAULT 'active',
    first_seen_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    last_seen_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    last_ip VARCHAR(128),
    user_agent TEXT,
    capabilities TEXT NOT NULL DEFAULT '{}',
    revoked_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (app_id, user_id, device_id)
);
CREATE INDEX IF NOT EXISTS idx_admin_user_devices_tenant_user
    ON admin_user_devices (tenant_id, user_id);
CREATE INDEX IF NOT EXISTS idx_admin_user_devices_last_seen
    ON admin_user_devices (last_seen_at DESC);
CREATE INDEX IF NOT EXISTS idx_admin_user_devices_status
    ON admin_user_devices (tenant_id, status);

CREATE TABLE IF NOT EXISTS admin_feed_posts (
    feed_id VARCHAR(256) PRIMARY KEY,
    tenant_id TEXT NOT NULL,
    app_id BIGINT NOT NULL,
    author_id BIGINT NOT NULL,
    title TEXT,
    text TEXT NOT NULL,
    visibility VARCHAR(32) NOT NULL,
    status VARCHAR(32) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX IF NOT EXISTS idx_admin_feed_posts_tenant_app
    ON admin_feed_posts (tenant_id, app_id);
CREATE INDEX IF NOT EXISTS idx_admin_feed_posts_author
    ON admin_feed_posts (app_id, author_id);
CREATE INDEX IF NOT EXISTS idx_admin_feed_posts_status
    ON admin_feed_posts (status, updated_at);

CREATE TABLE IF NOT EXISTS admin_feed_post_states (
    feed_id VARCHAR(256) PRIMARY KEY,
    tenant_id TEXT NOT NULL,
    status VARCHAR(32) NOT NULL,
    reason TEXT,
    reviewer_id BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX IF NOT EXISTS idx_admin_feed_post_states_tenant
    ON admin_feed_post_states (tenant_id, status);

CREATE TABLE IF NOT EXISTS admin_feed_comment_states (
    comment_id VARCHAR(256) PRIMARY KEY,
    feed_id VARCHAR(256) NOT NULL,
    tenant_id TEXT NOT NULL,
    status VARCHAR(32) NOT NULL,
    reason TEXT,
    moderator_id BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX IF NOT EXISTS idx_admin_feed_comment_states_feed
    ON admin_feed_comment_states (feed_id, status);
CREATE INDEX IF NOT EXISTS idx_admin_feed_comment_states_tenant
    ON admin_feed_comment_states (tenant_id, status);

CREATE TABLE IF NOT EXISTS admin_bot_accounts (
    id BIGSERIAL PRIMARY KEY,
    username VARCHAR(128) NOT NULL,
    display_name TEXT,
    tenant_id TEXT NOT NULL,
    active BOOLEAN NOT NULL DEFAULT TRUE,
    capabilities TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (tenant_id, username)
);
CREATE INDEX IF NOT EXISTS idx_admin_bot_accounts_tenant_active
    ON admin_bot_accounts (tenant_id, active);

CREATE TABLE IF NOT EXISTS feed_message_refs (
    channel_id BIGINT NOT NULL,
    message_id BIGINT NOT NULL,
    feed_id TEXT NOT NULL,
    source_channel_id BIGINT,
    source_message_id BIGINT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (channel_id, message_id)
);
CREATE INDEX IF NOT EXISTS idx_feed_message_refs_feed_updated
    ON feed_message_refs (feed_id, updated_at);

CREATE TABLE IF NOT EXISTS feed_item_favorites (
    feed_id TEXT NOT NULL,
    user_id BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (feed_id, user_id)
);

CREATE TABLE IF NOT EXISTS feed_item_shares (
    share_id BIGSERIAL PRIMARY KEY,
    feed_id TEXT NOT NULL,
    user_id BIGINT NOT NULL,
    target TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX IF NOT EXISTS idx_feed_item_shares_feed
    ON feed_item_shares (feed_id);

CREATE TABLE IF NOT EXISTS feed_author_follows (
    author_id BIGINT NOT NULL,
    user_id BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (author_id, user_id)
);

CREATE TABLE IF NOT EXISTS updates_dead_letters (
    id TEXT PRIMARY KEY,
    event_payload TEXT NOT NULL,
    retry_count BIGINT NOT NULL,
    reason TEXT NOT NULL,
    created_at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_updates_dead_letters_created_at
    ON updates_dead_letters (created_at);

-- --------------------------------------------------------------------------
-- 默认基础数据
-- --------------------------------------------------------------------------
INSERT INTO tenants (id, name, domain, config, status)
VALUES (
    '00000000-0000-0000-0000-000000000001',
    '默认租户',
    'default',
    '{"max_users": 1000}',
    'active'
) ON CONFLICT (domain) DO NOTHING;

INSERT INTO users (id, tenant_id, username, email, password_hash, real_name, is_active)
VALUES (
    1,
    '00000000-0000-0000-0000-000000000001',
    'admin',
    'admin@example.com',
    '$argon2id$v=19$m=19456,t=2,p=1$fKZeNouyw2pWDIxeJ4S0Ow$YKR16ZC/dkeOHkWjGNEvdKwiadJISW6giJ857V2Kz0E',
    '超级管理员',
    TRUE
) ON CONFLICT ON CONSTRAINT unique_tenant_username DO NOTHING;

INSERT INTO routers (tenant_id, parent_id, path, name, component, redirect, title, icon, order_no, status)
SELECT NULL, 0, '/dashboard', 'Dashboard', 'LAYOUT', '/dashboard/analysis', '仪表盘', 'ion:grid-outline', 1, 1
WHERE NOT EXISTS (SELECT 1 FROM routers WHERE path = '/dashboard' AND tenant_id IS NULL);

INSERT INTO routers (tenant_id, parent_id, path, name, component, title, icon, order_no, status)
SELECT NULL, 1, 'analysis', 'Analysis', '/dashboard/analysis/index', '分析页', 'ion:stats-chart', 1, 1
WHERE NOT EXISTS (SELECT 1 FROM routers WHERE name = 'Analysis' AND tenant_id IS NULL);

INSERT INTO routers (tenant_id, parent_id, path, name, component, redirect, title, icon, order_no, status)
SELECT NULL, 0, '/system', 'System', 'LAYOUT', '/system/account', '系统管理', 'ion:settings-outline', 99, 1
WHERE NOT EXISTS (SELECT 1 FROM routers WHERE path = '/system' AND tenant_id IS NULL);

INSERT INTO casbin_rule (ptype, v0, v1, v2, v3)
SELECT 'p', 'admin', 'default', '*', '*'
WHERE NOT EXISTS (SELECT 1 FROM casbin_rule WHERE ptype = 'p' AND v0 = 'admin' AND v1 = 'default' AND v2 = '*');

INSERT INTO casbin_rule (ptype, v0, v1, v2)
SELECT 'g', 'admin', 'admin', 'default'
WHERE NOT EXISTS (SELECT 1 FROM casbin_rule WHERE ptype = 'g' AND v0 = 'admin' AND v1 = 'admin' AND v2 = 'default');

SELECT 'PostgreSQL initialization completed!' AS status;
