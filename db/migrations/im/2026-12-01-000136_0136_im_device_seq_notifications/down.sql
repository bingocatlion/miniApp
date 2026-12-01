DROP INDEX ab_im.idx_event_dedup_device_seq_pending;

ALTER TABLE ab_im.event_dedup
    DROP COLUMN device_seq_partition,
    DROP COLUMN device_seq_first,
    DROP COLUMN device_seq_last,
    DROP COLUMN device_seq_next_attempt;
