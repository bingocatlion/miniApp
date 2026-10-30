-- f2 task 2.6 split (backend-copy-plan.md §5, ADR-0002: documents belongs to the im set).

-- Restore tenant_id to documents table
ALTER TABLE documents ADD COLUMN tenant_id UUID NOT NULL DEFAULT '00000000-0000-0000-0000-000000000000';
