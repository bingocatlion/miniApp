ALTER TABLE ab_im.event_dedup
    ADD COLUMN device_seq_partition text,
    ADD COLUMN device_seq_first bigint,
    ADD COLUMN device_seq_last bigint,
    ADD COLUMN device_seq_next_attempt bigint,
    ADD CONSTRAINT event_dedup_device_seq_range CHECK (
        (device_seq_partition IS NULL AND device_seq_first IS NULL AND device_seq_last IS NULL
         AND device_seq_next_attempt IS NULL) OR
        (device_seq_partition IS NOT NULL AND device_seq_first IS NOT NULL AND device_seq_last IS NOT NULL
         AND device_seq_next_attempt IS NOT NULL AND device_seq_first BETWEEN 1 AND device_seq_last)
    );

CREATE INDEX idx_event_dedup_device_seq_pending ON ab_im.event_dedup (device_seq_next_attempt, event_id)
    WHERE device_seq_partition IS NOT NULL;
