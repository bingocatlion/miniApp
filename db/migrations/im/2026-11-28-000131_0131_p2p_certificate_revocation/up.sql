-- The fenced IM worker can delete one verified-stale peer and record the matching event.
CREATE FUNCTION mp_im.invalidate_p2p_peer_proof(
    p_tenant uuid, p_app bigint, p_account bigint, p_device bigint, p_certificate text
) RETURNS boolean
LANGUAGE sql VOLATILE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    WITH removed AS (
        DELETE FROM ab_im.p2p_peers p
        USING ab_im.p2p_call_certificates c
        WHERE p.tenant_id = p_tenant AND p.app_id = p_app
          AND p.account_id = p_account AND p.device_id = p_device
          AND (c.tenant_id, c.app_id, c.account_id, c.device_id) =
              (p.tenant_id, p.app_id, p.account_id, p.device_id)
          AND c.certificate = p_certificate
        RETURNING p.tenant_id, p.app_id, p.account_id, p.device_id
    ), recorded AS (
        INSERT INTO ab_im.p2p_peer_revocation_events (tenant_id, app_id, account_id, device_id)
        SELECT tenant_id, app_id, account_id, device_id FROM removed
        RETURNING 1
    )
    SELECT EXISTS (SELECT FROM recorded);
$$;

REVOKE EXECUTE ON FUNCTION mp_im.invalidate_p2p_peer_proof(uuid,bigint,bigint,bigint,text) FROM PUBLIC;
