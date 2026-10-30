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
