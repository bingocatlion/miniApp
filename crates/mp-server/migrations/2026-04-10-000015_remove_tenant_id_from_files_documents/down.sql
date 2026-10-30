-- Restore tenant_id to files table
ALTER TABLE files ADD COLUMN tenant_id UUID NOT NULL DEFAULT '00000000-0000-0000-0000-000000000000';

-- Restore tenant_id to documents table
ALTER TABLE documents ADD COLUMN tenant_id UUID NOT NULL DEFAULT '00000000-0000-0000-0000-000000000000';
