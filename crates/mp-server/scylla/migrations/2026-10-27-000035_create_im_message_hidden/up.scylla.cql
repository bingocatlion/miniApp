-- S4-C14 (P2-IM, user decision 2026-10-27): Scylla counterpart of ab_im.im_message_hidden ("delete for me").
-- One partition per (app, user); clustering by message id answers "which of these messages are hidden for me".
-- tenant_id is a documented parity gap (Scylla has no RLS; isolation by the app-keyed partition, ADR-0022).
CREATE TABLE IF NOT EXISTS im_message_hidden (
    app_id bigint,
    user_id bigint,
    message_id uuid,
    hidden_at timestamp,
    PRIMARY KEY ((app_id, user_id), message_id)
);
