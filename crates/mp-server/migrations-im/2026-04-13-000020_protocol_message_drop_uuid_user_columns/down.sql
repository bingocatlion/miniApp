-- Restore UUID user columns for protocol message tables.

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
        FROM information_schema.columns
        WHERE table_name = 'protocol_messages' AND column_name = 'sender_id'
    ) THEN
        ALTER TABLE protocol_messages
            ADD COLUMN sender_id UUID;
    END IF;
END
$$;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
        FROM information_schema.columns
        WHERE table_name = 'protocol_offline_messages' AND column_name = 'target_user_id'
    ) THEN
        ALTER TABLE protocol_offline_messages
            ADD COLUMN target_user_id UUID;
    END IF;
END
$$;

UPDATE protocol_messages pm
SET sender_id = pum.user_uuid
FROM protocol_user_id_mappings pum
WHERE pm.app_id = pum.app_id
  AND pm.sender_protocol_user_id = pum.protocol_user_id
  AND pm.sender_id IS NULL;

UPDATE protocol_offline_messages pom
SET target_user_id = pum.user_uuid
FROM protocol_user_id_mappings pum
WHERE pom.app_id = pum.app_id
  AND pom.target_protocol_user_id = pum.protocol_user_id
  AND pom.target_user_id IS NULL;

CREATE INDEX IF NOT EXISTS idx_protocol_messages_sender_id
    ON protocol_messages(sender_id);

CREATE INDEX IF NOT EXISTS idx_protocol_offline_messages_target_user_id
    ON protocol_offline_messages(target_user_id);
