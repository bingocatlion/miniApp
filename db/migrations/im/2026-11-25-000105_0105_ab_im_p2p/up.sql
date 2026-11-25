-- P2P peer discovery and offline mailbox (ADR-0001). Reuse the platform IM
-- role grants and RLS from roles.sql and rls.sql, applied by the migration runner.

CREATE TABLE ab_im.p2p_peers (
    app_id bigint NOT NULL,
    account_id bigint NOT NULL,
    device_id bigint NOT NULL,
    endpoint_id varchar(128) NOT NULL,
    endpoint_ticket text NOT NULL,
    relay_url text NOT NULL,
    direct_addrs_json text NOT NULL DEFAULT '[]',
    device_name varchar(255) NOT NULL,
    platform varchar(64) NOT NULL,
    updated_at bigint NOT NULL,
    expires_at bigint NOT NULL,
    web_relay_only boolean NOT NULL DEFAULT false,
    tenant_id uuid NOT NULL,
    PRIMARY KEY (app_id, account_id, device_id),
    FOREIGN KEY (tenant_id, app_id) REFERENCES ab_im.tenant_app_id_mappings (tenant_id, app_id)
);
CREATE INDEX idx_p2p_peers_account ON ab_im.p2p_peers (app_id, account_id, expires_at);
CREATE TRIGGER tg_p2p_peers_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.p2p_peers
    FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.p2p_peers ENABLE ALWAYS TRIGGER tg_p2p_peers_tenant;

CREATE TABLE ab_im.p2p_mailbox_items (
    app_id bigint NOT NULL,
    item_id varchar(128) NOT NULL,
    sender_account_id bigint NOT NULL,
    sender_device_id bigint NOT NULL,
    target_account_id bigint NOT NULL,
    target_device_id bigint NOT NULL,
    payload_type integer NOT NULL,
    encrypted_payload bytea NOT NULL,
    encrypted_file_refs text NOT NULL DEFAULT '[]',
    size_bytes bigint NOT NULL CHECK (size_bytes >= 0),
    route integer NOT NULL,
    delivery_state integer NOT NULL,
    trace_id varchar(128) NOT NULL,
    created_at bigint NOT NULL,
    expires_at bigint NOT NULL,
    tenant_id uuid NOT NULL,
    PRIMARY KEY (app_id, target_account_id, target_device_id, item_id),
    FOREIGN KEY (tenant_id, app_id) REFERENCES ab_im.tenant_app_id_mappings (tenant_id, app_id)
);
CREATE INDEX idx_p2p_mailbox_target ON ab_im.p2p_mailbox_items (app_id, target_account_id, target_device_id, created_at);
CREATE INDEX idx_p2p_mailbox_expiry ON ab_im.p2p_mailbox_items (app_id, expires_at);
CREATE INDEX idx_p2p_mailbox_sender ON ab_im.p2p_mailbox_items (app_id, sender_account_id, sender_device_id);
CREATE TRIGGER tg_p2p_mailbox_items_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.p2p_mailbox_items
    FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.p2p_mailbox_items ENABLE ALWAYS TRIGGER tg_p2p_mailbox_items_tenant;

-- Some older binaries created unqualified tables at runtime. Import rows that
-- have an authoritative, existing application mapping, leaving the originals intact.
DO $$
BEGIN
    IF to_regclass('public.p2p_peers') IS NOT NULL THEN
        INSERT INTO ab_im.p2p_peers (
            app_id, account_id, device_id, endpoint_id, endpoint_ticket, relay_url,
            direct_addrs_json, device_name, platform, updated_at, expires_at, web_relay_only, tenant_id
        )
        SELECT p.app_id, p.account_id, p.device_id, p.endpoint_id, p.endpoint_ticket, p.relay_url,
            p.direct_addrs_json, p.device_name, p.platform, p.updated_at, p.expires_at, p.web_relay_only, m.tenant_id
        FROM public.p2p_peers p JOIN ab_im.tenant_app_id_mappings m ON m.app_id = p.app_id;
    END IF;
    IF to_regclass('public.p2p_mailbox_items') IS NOT NULL THEN
        INSERT INTO ab_im.p2p_mailbox_items (
            app_id, item_id, sender_account_id, sender_device_id, target_account_id, target_device_id,
            payload_type, encrypted_payload, encrypted_file_refs, size_bytes, route, delivery_state,
            trace_id, created_at, expires_at, tenant_id
        )
        SELECT p.app_id, p.item_id, p.sender_account_id, p.sender_device_id, p.target_account_id, p.target_device_id,
            p.payload_type, p.encrypted_payload, p.encrypted_file_refs, p.size_bytes, p.route, p.delivery_state,
            p.trace_id, p.created_at, p.expires_at, m.tenant_id
        FROM public.p2p_mailbox_items p JOIN ab_im.tenant_app_id_mappings m ON m.app_id = p.app_id;
    END IF;
END $$;
