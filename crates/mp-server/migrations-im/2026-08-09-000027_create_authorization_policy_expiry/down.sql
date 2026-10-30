DROP TRIGGER IF EXISTS authorization_policy_expiry_after_session_write ON auth_refresh_sessions;
DROP FUNCTION IF EXISTS refresh_authorization_policy_expiry();
DROP TABLE IF EXISTS authorization_policy_expiry;
