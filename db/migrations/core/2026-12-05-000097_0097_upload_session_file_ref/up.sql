-- Resolve the feature's public file address within its authenticated app and tenant.
CREATE INDEX ix_upload_session_file_ref
ON mp_file.upload_session (tenant_id, miniapp_id, file_id, purpose)
WHERE file_id IS NOT NULL;
