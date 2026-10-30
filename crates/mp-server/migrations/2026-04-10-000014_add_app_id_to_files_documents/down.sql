-- Revert: remove app_id from files and documents tables

DROP INDEX IF EXISTS idx_files_app_id;
DROP INDEX IF EXISTS idx_files_app_id_md5;
DROP INDEX IF EXISTS idx_files_app_id_uploader;
ALTER TABLE files DROP COLUMN IF EXISTS app_id;

DROP INDEX IF EXISTS idx_documents_app_id;
DROP INDEX IF EXISTS idx_documents_app_id_creator;
ALTER TABLE documents DROP COLUMN IF EXISTS app_id;
