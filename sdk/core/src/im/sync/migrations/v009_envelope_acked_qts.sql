CREATE TABLE IF NOT EXISTS envelope_acked_qts (
    app_id INTEGER NOT NULL,
    account_ref TEXT NOT NULL,
    device_ref TEXT NOT NULL,
    qts INTEGER NOT NULL CHECK (qts >= 0),
    PRIMARY KEY (app_id, account_ref, device_ref)
);
