-- Recent peer invalidations are consumed independently by each IM node.
CREATE TABLE ab_im.p2p_peer_revocation_events (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    account_id bigint NOT NULL,
    device_id bigint NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (tenant_id, app_id) REFERENCES ab_im.tenant_app_id_mappings (tenant_id, app_id) ON DELETE CASCADE
);
CREATE INDEX idx_p2p_peer_revocation_app ON ab_im.p2p_peer_revocation_events (app_id, id);
CREATE INDEX idx_p2p_peer_revocation_expiry ON ab_im.p2p_peer_revocation_events (created_at, id);

CREATE OR REPLACE FUNCTION mp_im.purge_revoked_p2p_peers(p_limit bigint) RETURNS bigint
LANGUAGE sql VOLATILE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    WITH expired AS (
        SELECT id FROM ab_im.p2p_peer_revocation_events WHERE created_at < now() - interval '5 minutes'
        ORDER BY created_at, id LIMIT least(greatest(p_limit, 0), 1000)
        FOR UPDATE SKIP LOCKED
    ), pruned AS (
        DELETE FROM ab_im.p2p_peer_revocation_events e USING expired x WHERE e.id = x.id
    ), victims AS (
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
        RETURNING p.tenant_id, p.app_id, p.account_id, p.device_id
    ), recorded AS (
        INSERT INTO ab_im.p2p_peer_revocation_events (tenant_id, app_id, account_id, device_id)
        SELECT tenant_id, app_id, account_id, device_id FROM removed
        RETURNING 1
    )
    SELECT count(*) FROM recorded;
$$;
