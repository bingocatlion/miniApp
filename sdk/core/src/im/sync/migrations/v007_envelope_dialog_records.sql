CREATE TABLE IF NOT EXISTS envelope_dialog_records (
    app_id INTEGER NOT NULL,
    account_ref TEXT NOT NULL,
    device_ref TEXT NOT NULL,
    peer_id INTEGER NOT NULL CHECK (peer_id >= 0),
    payload BLOB NOT NULL,
    PRIMARY KEY (app_id, account_ref, device_ref, peer_id)
);
