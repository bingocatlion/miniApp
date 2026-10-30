-- Native messages.deleteHistory lookup: app + peer + protocol id/date bounds.
CREATE INDEX IF NOT EXISTS idx_protocol_messages_history_scope
    ON protocol_messages (app_id, target_type, target_id, protocol_message_id, created_at);
