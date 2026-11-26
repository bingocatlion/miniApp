CREATE TABLE IF NOT EXISTS envelope_sync_state (
    app_id INTEGER NOT NULL,
    account_ref TEXT NOT NULL,
    device_ref TEXT NOT NULL,
    pts INTEGER NOT NULL,
    qts INTEGER NOT NULL,
    date INTEGER NOT NULL,
    seq INTEGER NOT NULL,
    PRIMARY KEY (app_id, account_ref, device_ref)
) WITHOUT ROWID;

PRAGMA user_version = 5;
