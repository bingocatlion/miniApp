DROP FUNCTION mp_im.read_platform_wire2_user_session(uuid,uuid,uuid,bigint,bigint,bigint,timestamptz);
DROP FUNCTION mp_im.prepare_user_credentials(uuid,bytea,bytea,uuid,mp_platform.environment,bigint,timestamptz);
DROP FUNCTION mp_im.resolve_user_im_access(uuid,uuid,uuid,uuid,mp_platform.environment,bytea,uuid,timestamptz);
DROP INDEX mp_auth.ix_access_token_im_session;
ALTER TABLE mp_auth.access_token DROP COLUMN im_session_id;
