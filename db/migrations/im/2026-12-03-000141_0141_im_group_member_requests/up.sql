CREATE TABLE ab_im.group_member_requests (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL CHECK (app_id > 0),
    actor_id bigint NOT NULL CHECK (actor_id > 0),
    operation_id uuid NOT NULL CHECK (operation_id <> '00000000-0000-0000-0000-000000000000'::uuid),
    operation_kind text NOT NULL CHECK (operation_kind IN ('invite')),
    group_id bigint NOT NULL,
    target_id bigint NOT NULL CHECK (target_id > 0),
    changed boolean NOT NULL,
    member_revision bigint NOT NULL CHECK (member_revision >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, app_id, actor_id, operation_id),
    FOREIGN KEY (tenant_id, app_id) REFERENCES ab_im.tenant_app_id_mappings(tenant_id, app_id),
    FOREIGN KEY (tenant_id, app_id, group_id) REFERENCES ab_im.chats(tenant_id, app_id, id)
);
COMMENT ON TABLE ab_im.group_member_requests IS
    'Committed basic-group member operation receipts. Independent of transport, device and current roster.';
