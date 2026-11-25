-- Scope each R2 lookup to one terminal user, including rows in the daily partitions.
CREATE INDEX ix_device_key_tenant_user ON mp_auth.device_key (tenant_id, user_id, id)
    WHERE user_id IS NOT NULL;
CREATE INDEX ix_device_session_live_tenant_user ON mp_auth.device_session (tenant_id, user_id)
    WHERE user_id IS NOT NULL AND revoked_at IS NULL;
CREATE INDEX ix_refresh_family_tenant_user ON mp_auth.refresh_family (tenant_id, user_id)
    WHERE user_id IS NOT NULL;
CREATE INDEX ix_access_token_live_tenant_user ON mp_auth.access_token (tenant_id, user_id)
    WHERE kind = 'user' AND user_id IS NOT NULL AND revoked_at IS NULL;
CREATE INDEX ix_host_session_tenant_user ON mp_dist.host_session (tenant_id, user_id);

-- Remove old host credentials after the scoped user's state transition, regardless of host state.
CREATE FUNCTION mp_auth.delete_disabled_user_host_sessions(p_tenant_id uuid, p_user_id uuid)
RETURNS void LANGUAGE plpgsql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
BEGIN
    IF nullif(current_setting('ab.tenant_id', true), '')::uuid IS DISTINCT FROM p_tenant_id THEN
        RAISE EXCEPTION 'terminal user revocation scope mismatch' USING ERRCODE = '42501';
    END IF;
    DELETE FROM mp_dist.host_session hs
    USING mp_auth.mp_user u
    WHERE hs.tenant_id = p_tenant_id AND hs.user_id = p_user_id
      AND u.tenant_id = hs.tenant_id AND u.id = hs.user_id AND u.host_app_id = hs.host_app_id
      AND u.source = 'host' AND u.state IN ('banned', 'deleted');
END;
$$;
REVOKE EXECUTE ON FUNCTION mp_auth.delete_disabled_user_host_sessions(uuid, uuid) FROM PUBLIC;
