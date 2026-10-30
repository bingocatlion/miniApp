CREATE TABLE IF NOT EXISTS channel_join_requests (
    channel_id BIGINT NOT NULL,
    user_id BIGINT NOT NULL,
    requested_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (channel_id, user_id)
);

CREATE INDEX IF NOT EXISTS idx_channel_join_requests_channel_id
    ON channel_join_requests (channel_id);

CREATE INDEX IF NOT EXISTS idx_channel_join_requests_requested_at
    ON channel_join_requests (requested_at);
