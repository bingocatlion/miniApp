-- Rollback protocol user id columns for protocol message tables.

DROP INDEX IF EXISTS idx_protocol_messages_app_sender_protocol_user;
DROP INDEX IF EXISTS idx_protocol_offline_messages_app_target_protocol_user;

DO $$
BEGIN
    IF EXISTS (
        SELECT 1
        FROM information_schema.columns
        WHERE table_name = 'protocol_messages' AND column_name = 'sender_protocol_user_id'
    ) THEN
        ALTER TABLE protocol_messages
            DROP COLUMN sender_protocol_user_id;
    END IF;
END
$$;

DO $$
BEGIN
    IF EXISTS (
        SELECT 1
        FROM information_schema.columns
        WHERE table_name = 'protocol_offline_messages' AND column_name = 'target_protocol_user_id'
    ) THEN
        ALTER TABLE protocol_offline_messages
            DROP COLUMN target_protocol_user_id;
    END IF;
END
$$;
