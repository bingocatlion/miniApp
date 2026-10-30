-- Revert: remove app_id from files and documents tables

DROP INDEX IF EXISTS idx_files_app_id;
DROP INDEX IF EXISTS idx_files_app_id_md5;
DROP INDEX IF EXISTS idx_files_app_id_uploader;
ALTER TABLE files DROP COLUMN IF EXISTS app_id;


-- f2 task 2.6 split (backend-copy-plan.md §5, ADR-0002: documents belongs to the im set): the documents part moved to migrations-im/2026-04-10-000014_add_app_id_to_documents_im.
