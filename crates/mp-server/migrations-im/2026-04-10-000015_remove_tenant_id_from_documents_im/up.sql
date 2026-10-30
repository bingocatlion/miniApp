-- f2 task 2.6 split (backend-copy-plan.md §5, ADR-0002: documents belongs to the im set): documents part of 2026-04-10-000015_remove_tenant_id_from_files_documents.

-- Remove tenant_id from documents table (app_id is now the data isolation key)
DO $$ BEGIN
    IF EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='documents' AND column_name='tenant_id') THEN
        ALTER TABLE documents DROP COLUMN tenant_id;
    END IF;
END $$;
