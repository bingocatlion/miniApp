-- Remove tenant_id from files table (app_id is now the data isolation key)
DO $$ BEGIN
    IF EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='files' AND column_name='tenant_id') THEN
        ALTER TABLE files DROP COLUMN tenant_id;
    END IF;
END $$;

-- f2 task 2.6 split (backend-copy-plan.md §5, ADR-0002: documents belongs to the im set): the documents part moved to migrations-im/2026-04-10-000015_remove_tenant_id_from_documents_im.
