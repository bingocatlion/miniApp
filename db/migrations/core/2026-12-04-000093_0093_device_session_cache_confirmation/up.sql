-- A hint matches only when the ordinary session authority still returns that one binding.
CREATE FUNCTION mp_auth.confirm_device_session(
    p_digest bytea, p_now timestamptz, p_tenant uuid, p_host uuid, p_device uuid,
    p_user uuid, p_host_session uuid, p_created_at timestamptz, p_expires_at timestamptz
) RETURNS boolean LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT count(*) = 1 AND COALESCE(bool_and(
        active.tenant_id = p_tenant AND active.host_app_id = p_host
        AND active.device_key_id = p_device AND active.user_id IS NOT DISTINCT FROM p_user
        AND active.host_session_id IS NOT DISTINCT FROM p_host_session
        AND active.created_at = p_created_at AND active.expires_at = p_expires_at
    ), false)
    FROM mp_auth.resolve_device_session(p_digest, p_now) active;
$$;
REVOKE EXECUTE ON FUNCTION mp_auth.confirm_device_session(
    bytea, timestamptz, uuid, uuid, uuid, uuid, uuid, timestamptz, timestamptz
) FROM PUBLIC;
