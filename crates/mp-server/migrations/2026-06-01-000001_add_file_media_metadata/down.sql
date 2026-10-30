DROP INDEX IF EXISTS idx_files_app_source_file_id;
DROP INDEX IF EXISTS idx_files_app_cover_file_id;
DROP INDEX IF EXISTS idx_files_app_source_uuid;
DROP INDEX IF EXISTS idx_files_app_media_role;

ALTER TABLE files DROP COLUMN IF EXISTS processing_error_json;
ALTER TABLE files DROP COLUMN IF EXISTS processing_status;
ALTER TABLE files DROP COLUMN IF EXISTS media_metadata_json;
ALTER TABLE files DROP COLUMN IF EXISTS cover_params_json;
ALTER TABLE files DROP COLUMN IF EXISTS cover_file_id;
ALTER TABLE files DROP COLUMN IF EXISTS source_file_id;
ALTER TABLE files DROP COLUMN IF EXISTS source_uuid;
ALTER TABLE files DROP COLUMN IF EXISTS variant_param_hash;
ALTER TABLE files DROP COLUMN IF EXISTS variant_type;
ALTER TABLE files DROP COLUMN IF EXISTS relation_flags;
ALTER TABLE files DROP COLUMN IF EXISTS media_role;
