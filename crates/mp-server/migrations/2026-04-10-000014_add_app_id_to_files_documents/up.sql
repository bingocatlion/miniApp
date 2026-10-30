-- ============================================================================
-- Migration: add_app_id_to_files_documents
-- Purpose: Add app_id column to files and documents tables for multi-tenant isolation
-- Date: 2026-04-10
-- ============================================================================

-- 1. Add app_id to files table
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='files' AND column_name='app_id') THEN
        ALTER TABLE files ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0;
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS idx_files_app_id ON files(app_id);
CREATE INDEX IF NOT EXISTS idx_files_app_id_md5 ON files(app_id, md5_hash) WHERE deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS idx_files_app_id_uploader ON files(app_id, uploader_id);

-- f2 task 2.6 split (backend-copy-plan.md §5, ADR-0002: documents belongs to the im set): the documents part moved to migrations-im/2026-04-10-000014_add_app_id_to_documents_im.
