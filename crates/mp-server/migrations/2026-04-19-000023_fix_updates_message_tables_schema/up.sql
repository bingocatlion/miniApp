-- Ensure updates message tables match Diesel unified backend expectations.
-- Both pts_messages and qts_messages must include channel_id.

ALTER TABLE pts_messages
    ADD COLUMN IF NOT EXISTS channel_id BIGINT NOT NULL DEFAULT 0;

ALTER TABLE qts_messages
    ADD COLUMN IF NOT EXISTS channel_id BIGINT NOT NULL DEFAULT 0;
