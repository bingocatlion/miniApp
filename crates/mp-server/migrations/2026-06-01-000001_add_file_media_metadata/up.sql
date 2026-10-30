-- Add file media metadata and relation fields for SDK V5 file resources.
ALTER TABLE files ADD COLUMN IF NOT EXISTS media_role VARCHAR(32);
ALTER TABLE files ADD COLUMN IF NOT EXISTS relation_flags INTEGER;
ALTER TABLE files ADD COLUMN IF NOT EXISTS variant_type VARCHAR(64);
ALTER TABLE files ADD COLUMN IF NOT EXISTS variant_param_hash BIGINT;
ALTER TABLE files ADD COLUMN IF NOT EXISTS source_uuid VARCHAR(64);
ALTER TABLE files ADD COLUMN IF NOT EXISTS source_file_id VARCHAR(256);
ALTER TABLE files ADD COLUMN IF NOT EXISTS cover_file_id VARCHAR(256);
ALTER TABLE files ADD COLUMN IF NOT EXISTS cover_params_json TEXT;
ALTER TABLE files ADD COLUMN IF NOT EXISTS media_metadata_json TEXT;
ALTER TABLE files ADD COLUMN IF NOT EXISTS processing_status VARCHAR(32);
ALTER TABLE files ADD COLUMN IF NOT EXISTS processing_error_json TEXT;

CREATE INDEX IF NOT EXISTS idx_files_app_media_role ON files(app_id, media_role);
CREATE INDEX IF NOT EXISTS idx_files_app_source_uuid ON files(app_id, source_uuid);
CREATE INDEX IF NOT EXISTS idx_files_app_cover_file_id ON files(app_id, cover_file_id);
CREATE INDEX IF NOT EXISTS idx_files_app_source_file_id ON files(app_id, source_file_id);
