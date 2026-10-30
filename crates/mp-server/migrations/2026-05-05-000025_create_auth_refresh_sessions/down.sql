DROP INDEX IF EXISTS idx_auth_refresh_sessions_active;
DROP INDEX IF EXISTS idx_auth_refresh_sessions_last_seen;
DROP INDEX IF EXISTS idx_auth_refresh_sessions_tenant_user;
DROP INDEX IF EXISTS idx_auth_refresh_sessions_scope;
DROP INDEX IF EXISTS idx_auth_refresh_sessions_app_auth;
DROP TABLE IF EXISTS auth_refresh_sessions;
