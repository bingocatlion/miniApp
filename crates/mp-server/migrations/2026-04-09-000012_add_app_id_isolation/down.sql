-- ============================================================================
-- Rollback: add_app_id_isolation
-- ============================================================================

-- Remove app_id from casbin_rule
DROP INDEX IF EXISTS idx_casbin_rule_app_id;
ALTER TABLE casbin_rule DROP COLUMN IF EXISTS app_id;

-- Remove app_id from matchmaking_templates
DROP INDEX IF EXISTS idx_matchmaking_templates_app_id;
ALTER TABLE matchmaking_templates DROP COLUMN IF EXISTS app_id;

-- Remove app_id from matchmaking
DROP INDEX IF EXISTS idx_matchmaking_app_id;
ALTER TABLE matchmaking DROP COLUMN IF EXISTS app_id;

-- Remove app_id from protocol_offline_messages
DROP INDEX IF EXISTS idx_protocol_offline_msg_app;
ALTER TABLE protocol_offline_messages DROP COLUMN IF EXISTS app_id;

-- Restore user_privacy_rules PK
ALTER TABLE user_privacy_rules DROP CONSTRAINT user_privacy_rules_pkey;
ALTER TABLE user_privacy_rules ADD PRIMARY KEY (owner_user_id, privacy_key, rule_order);
ALTER TABLE user_privacy_rules DROP COLUMN IF EXISTS app_id;

-- Restore user_blocked_users PK
ALTER TABLE user_blocked_users DROP CONSTRAINT user_blocked_users_pkey;
ALTER TABLE user_blocked_users ADD PRIMARY KEY (owner_user_id, blocked_user_id);
ALTER TABLE user_blocked_users DROP COLUMN IF EXISTS app_id;

-- Restore user_contacts PK
ALTER TABLE user_contacts DROP CONSTRAINT user_contacts_pkey;
ALTER TABLE user_contacts ADD PRIMARY KEY (owner_user_id, contact_user_id);
ALTER TABLE user_contacts DROP COLUMN IF EXISTS app_id;

-- Restore forum_topics
DROP INDEX IF EXISTS idx_forum_topics_app_channel;
ALTER TABLE forum_topics DROP COLUMN IF EXISTS app_id;

-- Restore channel_join_requests PK
ALTER TABLE channel_join_requests DROP CONSTRAINT channel_join_requests_pkey;
ALTER TABLE channel_join_requests ADD PRIMARY KEY (channel_id, user_id);
ALTER TABLE channel_join_requests DROP COLUMN IF EXISTS app_id;

-- Restore channel_participants PK
DROP INDEX IF EXISTS idx_channel_participants_app_user;
ALTER TABLE channel_participants DROP CONSTRAINT channel_participants_pkey;
ALTER TABLE channel_participants ADD PRIMARY KEY (channel_id, user_id);
ALTER TABLE channel_participants DROP COLUMN IF EXISTS app_id;

-- Restore channels username index and remove app_id
DROP INDEX IF EXISTS idx_channels_username_active;
DROP INDEX IF EXISTS idx_channels_app_id;
ALTER TABLE channels DROP COLUMN IF EXISTS app_id;
CREATE UNIQUE INDEX idx_channels_username_active
    ON channels (LOWER(username))
    WHERE username IS NOT NULL AND deleted_at IS NULL;

-- Restore chat_participants PK
DROP INDEX IF EXISTS idx_chat_participants_app_user;
ALTER TABLE chat_participants DROP CONSTRAINT chat_participants_pkey;
ALTER TABLE chat_participants ADD PRIMARY KEY (chat_id, user_id);
ALTER TABLE chat_participants DROP COLUMN IF EXISTS app_id;

-- Restore chats
DROP INDEX IF EXISTS idx_chats_app_id_creator;
DROP INDEX IF EXISTS idx_chats_app_id;
ALTER TABLE chats DROP COLUMN IF EXISTS app_id;

-- Restore protocol_user_id_mappings
ALTER TABLE protocol_user_id_mappings DROP CONSTRAINT IF EXISTS uq_protocol_user_id_per_app;
ALTER TABLE protocol_user_id_mappings DROP CONSTRAINT protocol_user_id_mappings_pkey;
ALTER TABLE protocol_user_id_mappings ADD PRIMARY KEY (user_uuid);
ALTER TABLE protocol_user_id_mappings
    ADD CONSTRAINT protocol_user_id_mappings_protocol_user_id_key UNIQUE (protocol_user_id);
ALTER TABLE protocol_user_id_mappings DROP COLUMN IF EXISTS app_id;

-- Restore protocol_id_allocators (remove app_id from PK)
CREATE TABLE protocol_id_allocators_backup AS SELECT * FROM protocol_id_allocators;
DROP TABLE protocol_id_allocators;
CREATE TABLE protocol_id_allocators (
    peer_type VARCHAR(32) PRIMARY KEY,
    next_id BIGINT NOT NULL,
    min_id BIGINT NOT NULL,
    max_id BIGINT NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT chk_protocol_id_allocator_bounds CHECK (min_id <= next_id AND next_id <= max_id + 1)
);
INSERT INTO protocol_id_allocators (peer_type, next_id, min_id, max_id, updated_at)
SELECT peer_type, MAX(next_id), MIN(min_id), MAX(max_id), MAX(updated_at)
FROM protocol_id_allocators_backup
GROUP BY peer_type;
DROP TABLE protocol_id_allocators_backup;

-- Drop tenant_app_id_mappings
DROP INDEX IF EXISTS idx_tam_app_id;
DROP TABLE IF EXISTS tenant_app_id_mappings;
