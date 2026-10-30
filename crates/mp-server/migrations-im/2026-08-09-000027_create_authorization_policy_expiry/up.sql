CREATE TABLE IF NOT EXISTS authorization_policy_expiry (
    tenant_id UUID NOT NULL,
    app_id BIGINT NOT NULL,
    user_id BIGINT NOT NULL,
    policy_version BIGINT NOT NULL CHECK (policy_version > 0),
    due_at_ms BIGINT NOT NULL,
    lease_owner TEXT,
    lease_token UUID,
    lease_expires_at_ms BIGINT,
    PRIMARY KEY (tenant_id, app_id, user_id)
);

CREATE INDEX IF NOT EXISTS idx_authorization_policy_expiry_due
    ON authorization_policy_expiry (due_at_ms, lease_expires_at_ms);

CREATE OR REPLACE FUNCTION refresh_authorization_policy_expiry() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM authorization_policy_expiry
    WHERE tenant_id = NEW.tenant_id AND app_id = NEW.app_id AND user_id = NEW.user_id;

    INSERT INTO authorization_policy_expiry (tenant_id, app_id, user_id, policy_version, due_at_ms)
    SELECT p.tenant_id, p.app_id, p.user_id, p.version,
           FLOOR(EXTRACT(EPOCH FROM MIN(s.last_seen_at + p.authorization_ttl_days * INTERVAL '1 day')) * 1000)::bigint
    FROM authorization_policies p
    JOIN auth_refresh_sessions s
      ON s.tenant_id = p.tenant_id AND s.app_id = p.app_id AND s.user_id = p.user_id
    WHERE p.tenant_id = NEW.tenant_id AND p.app_id = NEW.app_id AND p.user_id = NEW.user_id
      AND s.revoked_at IS NULL AND s.expires_at > NOW()
    GROUP BY p.tenant_id, p.app_id, p.user_id;
    RETURN NEW;
END;
$$;

DROP TRIGGER IF EXISTS authorization_policy_expiry_after_session_write ON auth_refresh_sessions;
CREATE TRIGGER authorization_policy_expiry_after_session_write
AFTER INSERT OR UPDATE OF last_seen_at ON auth_refresh_sessions
FOR EACH ROW EXECUTE FUNCTION refresh_authorization_policy_expiry();
