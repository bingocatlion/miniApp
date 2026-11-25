-- Rate-limit host key usage writes across serving processes and keep the role's write scope narrow.
CREATE FUNCTION mp_dist.mark_host_signing_key_used(
    p_tenant_id uuid, p_host_app_id uuid, p_key_id uuid, p_now timestamptz
) RETURNS void LANGUAGE sql VOLATILE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    UPDATE mp_identity.host_app_key k SET last_used_at = p_now
    FROM mp_identity.host_app h
    WHERE nullif(current_setting('ab.tenant_id', true), '')::uuid = p_tenant_id
      AND k.id = p_key_id AND k.host_app_id = p_host_app_id
      AND h.id = k.host_app_id AND h.tenant_id = p_tenant_id AND h.state = 'active'
      AND k.state IN ('active', 'rotating')
      AND (k.expires_at > p_now OR (k.state = 'active' AND k.expires_at IS NULL))
      AND (k.last_used_at IS NULL OR k.last_used_at <= p_now - interval '60 seconds');
$$;
REVOKE EXECUTE ON FUNCTION mp_dist.mark_host_signing_key_used(uuid, uuid, uuid, timestamptz) FROM PUBLIC;
