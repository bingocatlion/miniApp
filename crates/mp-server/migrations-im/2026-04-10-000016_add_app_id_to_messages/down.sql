-- Rollback: remove app_id from messages and protocol_messages

DROP INDEX IF EXISTS idx_messages_app_id_sender;
DROP INDEX IF EXISTS idx_messages_app_id;
ALTER TABLE messages DROP COLUMN app_id;

DROP INDEX IF EXISTS idx_protocol_messages_app_id_sender;
DROP INDEX IF EXISTS idx_protocol_messages_app_id;
ALTER TABLE protocol_messages DROP COLUMN app_id;
