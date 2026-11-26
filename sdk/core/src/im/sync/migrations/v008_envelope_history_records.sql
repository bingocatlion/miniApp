CREATE TABLE IF NOT EXISTS envelope_history_records (
    app_id      INTEGER NOT NULL,
    account_ref TEXT NOT NULL,
    device_ref  TEXT NOT NULL,
    peer_id     INTEGER NOT NULL CHECK (peer_id > 0),
    conv_seq    INTEGER NOT NULL CHECK (conv_seq >= 0),
    payload     BLOB NOT NULL,
    PRIMARY KEY (app_id, account_ref, device_ref, peer_id, conv_seq)
) WITHOUT ROWID;
