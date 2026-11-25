DROP FUNCTION mp_auth.delete_disabled_user_host_sessions(uuid, uuid);
DROP INDEX mp_dist.ix_host_session_tenant_user;
DROP INDEX mp_auth.ix_access_token_live_tenant_user;
DROP INDEX mp_auth.ix_refresh_family_tenant_user;
DROP INDEX mp_auth.ix_device_session_live_tenant_user;
DROP INDEX mp_auth.ix_device_key_tenant_user;
