CREATE TABLE IF NOT EXISTS p2p_mailbox_items (
    app_id BIGINT NOT NULL,
    item_id VARCHAR(128) NOT NULL,
    sender_account_id BIGINT NOT NULL,
    sender_device_id BIGINT NOT NULL,
    target_account_id BIGINT NOT NULL,
    target_device_id BIGINT NOT NULL,
    payload_type INTEGER NOT NULL,
    encrypted_payload BYTEA NOT NULL,
    encrypted_file_refs TEXT NOT NULL DEFAULT '[]',
    size_bytes BIGINT NOT NULL,
    route INTEGER NOT NULL,
    delivery_state INTEGER NOT NULL,
    trace_id VARCHAR(128) NOT NULL,
    created_at BIGINT NOT NULL,
    expires_at BIGINT NOT NULL,
    PRIMARY KEY (app_id, target_account_id, target_device_id, item_id)
);

CREATE INDEX IF NOT EXISTS idx_p2p_mailbox_target
    ON p2p_mailbox_items(app_id, target_account_id, target_device_id, created_at);

CREATE INDEX IF NOT EXISTS idx_p2p_mailbox_expiry
    ON p2p_mailbox_items(app_id, expires_at);

CREATE INDEX IF NOT EXISTS idx_p2p_mailbox_sender
    ON p2p_mailbox_items(app_id, sender_account_id, sender_device_id);
