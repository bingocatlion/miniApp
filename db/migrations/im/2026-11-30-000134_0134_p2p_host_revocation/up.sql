-- Standalone gateways maintain only the tenant/application pairs they serve.
CREATE INDEX idx_p2p_peer_revocation_app_expiry
    ON ab_im.p2p_peer_revocation_events (app_id, created_at, id);

CREATE FUNCTION mp_im.purge_revoked_p2p_peers_for_host(
    p_tenant uuid, p_app bigint, p_limit bigint
) RETURNS TABLE (pruned bigint, removed bigint)
LANGUAGE sql VOLATILE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    WITH expired AS (
        SELECT id FROM ab_im.p2p_peer_revocation_events
        WHERE tenant_id = p_tenant AND app_id = p_app
          AND created_at < now() - interval '5 minutes'
        ORDER BY created_at, id LIMIT least(greatest(p_limit, 0), 1000)
        FOR UPDATE SKIP LOCKED
    ), pruned_events AS (
        DELETE FROM ab_im.p2p_peer_revocation_events e USING expired x WHERE e.id = x.id
        RETURNING 1
    ), victims AS (
        SELECT p.account_id, p.device_id
        FROM ab_im.p2p_peers p
        JOIN ab_im.tenant_app_id_mappings m ON m.app_id = p.app_id AND m.tenant_id = p.tenant_id
        JOIN ab_im.device_ids d ON d.device_id = p.device_id
        JOIN mp_auth.device_key k ON k.id = d.device_key_id AND k.tenant_id = p.tenant_id
                                AND k.host_app_id = m.ab_app_id
        WHERE p.tenant_id = p_tenant AND p.app_id = p_app AND k.state = 'revoked'
        ORDER BY p.account_id, p.device_id
        LIMIT least(greatest(p_limit, 0), 1000)
        FOR UPDATE OF p SKIP LOCKED
    ), removed_peers AS (
        DELETE FROM ab_im.p2p_peers p USING victims v
        WHERE p.tenant_id = p_tenant AND p.app_id = p_app
          AND p.account_id = v.account_id AND p.device_id = v.device_id
        RETURNING p.tenant_id, p.app_id, p.account_id, p.device_id
    ), recorded AS (
        INSERT INTO ab_im.p2p_peer_revocation_events (tenant_id, app_id, account_id, device_id)
        SELECT tenant_id, app_id, account_id, device_id FROM removed_peers
        RETURNING 1
    )
    SELECT (SELECT count(*) FROM pruned_events), (SELECT count(*) FROM recorded);
$$;

REVOKE EXECUTE ON FUNCTION mp_im.purge_revoked_p2p_peers_for_host(uuid,bigint,bigint) FROM PUBLIC;
