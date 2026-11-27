-- Keep one verified device certificate per IM tuple independently of peer discovery TTL.
CREATE TABLE ab_im.p2p_call_certificates (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    account_id bigint NOT NULL,
    device_id bigint NOT NULL,
    certificate text NOT NULL,
    PRIMARY KEY (app_id, account_id, device_id),
    FOREIGN KEY (tenant_id, app_id) REFERENCES ab_im.tenant_app_id_mappings (tenant_id, app_id)
);

CREATE TRIGGER tg_p2p_call_certificates_tenant
    BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.p2p_call_certificates
    FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.p2p_call_certificates ENABLE ALWAYS TRIGGER tg_p2p_call_certificates_tenant;
