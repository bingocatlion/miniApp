DROP FUNCTION mp_im.prepare_device_credentials(uuid,bytea,uuid,mp_platform.environment,bigint,timestamptz);
DROP INDEX mp_auth.ix_device_session_im_session;
ALTER TABLE mp_auth.device_session DROP COLUMN im_session_id;
