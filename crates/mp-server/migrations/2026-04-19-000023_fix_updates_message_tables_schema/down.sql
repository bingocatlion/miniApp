-- Rollback added compatibility columns.
ALTER TABLE qts_messages DROP COLUMN IF EXISTS channel_id;
ALTER TABLE pts_messages DROP COLUMN IF EXISTS channel_id;
