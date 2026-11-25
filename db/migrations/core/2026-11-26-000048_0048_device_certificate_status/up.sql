CREATE INDEX ix_revocation_job_device_certificate ON mp_auth.revocation_job (tenant_id, created_at)
    WHERE reason IN ('user_banned', 'user_deleted', 'device_revoked', 'host_session_revoked',
                     'tenant_suspended', 'host_app_suspended');

-- A tenant-scoped reader may ask only for the status of one signed subject.
CREATE FUNCTION mp_auth.read_device_certificate_status(
    p_tenant uuid, p_host uuid, p_device uuid, p_user uuid, p_public_key bytea,
    p_not_before timestamptz, p_now timestamptz
) RETURNS text
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT CASE
      WHEN nullif(current_setting('ab.tenant_id', true), '')::uuid IS DISTINCT FROM p_tenant
        OR octet_length(p_public_key) <> 32
        OR NOT EXISTS (
            SELECT FROM mp_auth.device_key d
            JOIN mp_auth.mp_user u ON u.id = d.user_id AND u.tenant_id = d.tenant_id
            JOIN mp_identity.host_app h ON h.id = d.host_app_id AND h.tenant_id = d.tenant_id
            JOIN public.tenants t ON t.id = d.tenant_id
            WHERE d.tenant_id = p_tenant AND d.host_app_id = p_host
              AND d.id = p_device AND d.user_id = p_user AND d.public_key = p_public_key
              AND d.state = 'active' AND u.state = 'active' AND h.state = 'active' AND t.state = 'active'
              AND (u.source = 'native' OR (u.source = 'host' AND u.host_app_id = p_host AND EXISTS (
                  SELECT FROM mp_dist.host_session hs
                  WHERE hs.id = d.bound_host_session_id AND hs.tenant_id = p_tenant
                    AND hs.host_app_id = p_host AND hs.user_id = p_user AND hs.expires_at > p_now
              )))
              AND NOT EXISTS (
                  SELECT FROM mp_saas.tenant_settings ts
                  WHERE ts.tenant_id = p_tenant AND (ts.auth_policy -> 'disabled_scopes') ? 'p2p'
              )
        ) THEN 'inactive'
      WHEN EXISTS (
          SELECT FROM mp_auth.revocation_job j
          WHERE j.tenant_id = p_tenant AND j.created_at >= p_not_before
            AND j.reason IN ('user_banned', 'user_deleted', 'device_revoked', 'host_session_revoked',
                             'tenant_suspended', 'host_app_suspended')
            AND CASE j.reason
              WHEN 'tenant_suspended' THEN true
              WHEN 'host_app_suspended' THEN j.scope ->> 'host_app_id' = p_host::text
              WHEN 'host_session_revoked' THEN j.scope ->> 'host_app_id' = p_host::text
                                             AND j.scope ->> 'user_id' = p_user::text
              WHEN 'device_revoked' THEN j.scope ->> 'device_key_id' = p_device::text
              ELSE j.scope ->> 'user_id' = p_user::text
            END
      ) OR EXISTS (
          SELECT FROM mp_auth.device_session s
          WHERE s.tenant_id = p_tenant AND s.device_key_id = p_device
            AND s.user_id <> p_user AND s.created_at BETWEEN p_not_before AND p_now
      ) THEN 'superseded'
      ELSE 'active'
    END;
$$;
REVOKE EXECUTE ON FUNCTION mp_auth.read_device_certificate_status(
    uuid, uuid, uuid, uuid, bytea, timestamptz, timestamptz
) FROM PUBLIC;
