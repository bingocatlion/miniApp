DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
        FROM information_schema.columns
        WHERE table_name = 'protocol_messages'
          AND column_name = 'protocol_message_id'
    ) THEN
        ALTER TABLE protocol_messages
            ADD COLUMN protocol_message_id INTEGER;
    END IF;
END
$$;

UPDATE protocol_messages
SET protocol_message_id = NULLIF((metadata->>'protocol_message_id')::INTEGER, 0)
WHERE protocol_message_id IS NULL
  AND metadata ? 'protocol_message_id'
  AND (metadata->>'protocol_message_id') ~ '^[0-9]+$';

CREATE INDEX IF NOT EXISTS idx_protocol_messages_app_protocol_message_id
    ON protocol_messages(app_id, protocol_message_id);
