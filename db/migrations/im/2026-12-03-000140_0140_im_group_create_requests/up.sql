-- Stable client operation IDs survive transport, device and Auth session changes.
CREATE UNIQUE INDEX uq_chats_group_create_scope ON ab_im.chats(tenant_id, app_id, id);

CREATE TABLE ab_im.group_create_requests (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL CHECK (app_id > 0),
    creator_id bigint NOT NULL CHECK (creator_id > 0),
    operation_id uuid NOT NULL CHECK (operation_id <> '00000000-0000-0000-0000-000000000000'::uuid),
    group_id bigint NOT NULL,
    title varchar(255) NOT NULL CHECK (char_length(title) BETWEEN 1 AND 255),
    member_ids bigint[] NOT NULL CHECK (
        cardinality(member_ids) BETWEEN 1 AND 200
        AND array_ndims(member_ids) = 1
        AND array_position(member_ids, NULL) IS NULL
        AND 0 < ALL(member_ids)
    ),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, app_id, creator_id, operation_id),
    FOREIGN KEY (tenant_id, app_id) REFERENCES ab_im.tenant_app_id_mappings(tenant_id, app_id),
    FOREIGN KEY (tenant_id, app_id, group_id) REFERENCES ab_im.chats(tenant_id, app_id, id)
);
COMMENT ON TABLE ab_im.group_create_requests IS
    'Basic-group operation receipts committed with metadata and initial member SEQs; retain across soft deletion and never cascade away retry identity.';
