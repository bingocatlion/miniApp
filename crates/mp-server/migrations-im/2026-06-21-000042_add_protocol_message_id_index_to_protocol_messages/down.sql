DROP INDEX IF EXISTS idx_protocol_messages_app_protocol_message_id;

ALTER TABLE protocol_messages
    DROP COLUMN IF EXISTS protocol_message_id;
