ALTER TABLE ab_im.delivery_msg_id_map
    ADD COLUMN delivery_seq_start bigint,
    ADD CONSTRAINT delivery_msg_id_map_range
        CHECK (delivery_seq_start IS NULL OR delivery_seq_start BETWEEN 1 AND delivery_seq);

COMMENT ON COLUMN ab_im.delivery_msg_id_map.delivery_seq_start IS
    'First L1 position covered by this transport frame. NULL denotes a legacy mapping with unknown coverage.';
