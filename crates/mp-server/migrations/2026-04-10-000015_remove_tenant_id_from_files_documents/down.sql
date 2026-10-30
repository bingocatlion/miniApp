-- Restore tenant_id to files table
ALTER TABLE files ADD COLUMN tenant_id UUID NOT NULL DEFAULT '00000000-0000-0000-0000-000000000000';

-- f2 task 2.6 split (backend-copy-plan.md §5, ADR-0002: documents belongs to the im set): the documents part moved to migrations-im/2026-04-10-000015_remove_tenant_id_from_documents_im.
