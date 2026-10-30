-- Rollback: Restore tenant_id to messages and protocol_messages

ALTER TABLE messages ADD COLUMN tenant_id UUID NOT NULL DEFAULT '00000000-0000-0000-0000-000000000000';
ALTER TABLE protocol_messages ADD COLUMN tenant_id UUID NOT NULL DEFAULT '00000000-0000-0000-0000-000000000000';

CREATE INDEX idx_messages_tenant_id ON messages(tenant_id);
CREATE INDEX idx_protocol_messages_tenant_id ON protocol_messages(tenant_id);
