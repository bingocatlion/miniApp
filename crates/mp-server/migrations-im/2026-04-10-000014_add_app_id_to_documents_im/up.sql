-- f2 task 2.6 split (backend-copy-plan.md §5, ADR-0002: documents belongs to the im set): documents part of 2026-04-10-000014_add_app_id_to_files_documents.

-- 2. Add app_id to documents table
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='documents' AND column_name='app_id') THEN
        ALTER TABLE documents ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0;
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS idx_documents_app_id ON documents(app_id);
CREATE INDEX IF NOT EXISTS idx_documents_app_id_creator ON documents(app_id, creator_id);
