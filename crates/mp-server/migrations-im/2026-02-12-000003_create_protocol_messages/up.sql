CREATE TABLE IF NOT EXISTS protocol_messages (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL,
    sender_id UUID NOT NULL,
    message_type VARCHAR(64) NOT NULL,
    target_type VARCHAR(64) NOT NULL,
    target_id VARCHAR(255),
    content TEXT NOT NULL,
    metadata JSONB,
    protocol_message_id INTEGER,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_protocol_messages_sender_id ON protocol_messages(sender_id);
CREATE INDEX IF NOT EXISTS idx_protocol_messages_target ON protocol_messages(target_type, target_id);
CREATE INDEX IF NOT EXISTS idx_protocol_messages_created_at ON protocol_messages(created_at DESC);

CREATE TABLE IF NOT EXISTS protocol_offline_messages (
    id UUID PRIMARY KEY,
    target_user_id UUID NOT NULL,
    payload JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_protocol_offline_messages_target_user_id
    ON protocol_offline_messages(target_user_id);
