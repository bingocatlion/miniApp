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

