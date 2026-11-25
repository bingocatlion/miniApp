-- Clears current peer rows for platform devices revoked in the same tenant and host.
CREATE FUNCTION mp_im.purge_revoked_p2p_peers(p_limit bigint) RETURNS bigint
LANGUAGE sql VOLATILE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    WITH victims AS (
        SELECT p.app_id, p.account_id, p.device_id
        FROM ab_im.p2p_peers p
        JOIN ab_im.tenant_app_id_mappings m ON m.app_id = p.app_id AND m.tenant_id = p.tenant_id
        JOIN ab_im.device_ids d ON d.device_id = p.device_id
        JOIN mp_auth.device_key k ON k.id = d.device_key_id AND k.tenant_id = p.tenant_id
                                AND k.host_app_id = m.ab_app_id
        WHERE k.state = 'revoked'
        ORDER BY p.app_id, p.account_id, p.device_id
        LIMIT least(greatest(p_limit, 0), 1000)
        FOR UPDATE OF p SKIP LOCKED
    ), removed AS (
        DELETE FROM ab_im.p2p_peers p USING victims v
        WHERE p.app_id = v.app_id AND p.account_id = v.account_id AND p.device_id = v.device_id
        RETURNING 1
    )
    SELECT count(*) FROM removed;
$$;
REVOKE EXECUTE ON FUNCTION mp_im.purge_revoked_p2p_peers(bigint) FROM PUBLIC;
