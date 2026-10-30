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
