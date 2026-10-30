-- Remove tenant_id from files table (app_id is now the data isolation key)
DO $$ BEGIN
    IF EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='files' AND column_name='tenant_id') THEN
        ALTER TABLE files DROP COLUMN tenant_id;
    END IF;
END $$;

-- Remove tenant_id from documents table (app_id is now the data isolation key)
DO $$ BEGIN
    IF EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='documents' AND column_name='tenant_id') THEN
        ALTER TABLE documents DROP COLUMN tenant_id;
    END IF;
END $$;
