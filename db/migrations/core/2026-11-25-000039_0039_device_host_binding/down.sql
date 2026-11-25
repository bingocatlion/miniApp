DROP FUNCTION mp_auth.lock_host_user_session(uuid, uuid, bytea, uuid, timestamptz);
DROP INDEX mp_auth.ix_active_device_host_session;
ALTER TABLE mp_auth.device_key DROP COLUMN bound_host_session_id;
