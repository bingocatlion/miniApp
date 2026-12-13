ALTER TABLE envelope_history_records RENAME TO envelope_history_records_v008;

CREATE TABLE envelope_history_records (
    app_id      INTEGER NOT NULL,
    account_ref TEXT NOT NULL,
    device_ref  TEXT NOT NULL,
    peer_id     INTEGER NOT NULL CHECK (peer_id <> 0 AND peer_id >= -9223372036854775807),
    conv_seq    INTEGER NOT NULL CHECK (conv_seq >= 0),
    payload     BLOB NOT NULL,
    PRIMARY KEY (app_id, account_ref, device_ref, peer_id, conv_seq)
) WITHOUT ROWID;

INSERT INTO envelope_history_records (app_id, account_ref, device_ref, peer_id, conv_seq, payload)
SELECT app_id, account_ref, device_ref, peer_id, conv_seq, payload
FROM envelope_history_records_v008;

DROP TABLE envelope_history_records_v008;
