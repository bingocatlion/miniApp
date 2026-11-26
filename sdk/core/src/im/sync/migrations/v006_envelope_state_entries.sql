CREATE TABLE IF NOT EXISTS envelope_state_entries (
    app_id INTEGER NOT NULL,
    account_ref TEXT NOT NULL,
    device_ref TEXT NOT NULL,
    entity_key TEXT NOT NULL,
    seq INTEGER NOT NULL CHECK (seq > 0),
    payload BLOB NOT NULL,
    PRIMARY KEY (app_id, account_ref, device_ref, entity_key)
);
