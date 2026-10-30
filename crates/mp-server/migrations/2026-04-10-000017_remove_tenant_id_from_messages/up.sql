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
