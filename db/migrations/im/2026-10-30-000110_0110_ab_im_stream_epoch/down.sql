-- Reverts 2026-10-27-100010_ab_im_stream_epoch.
DROP TRIGGER IF EXISTS tg_pts_counters_monotonic ON ab_im.pts_counters;
DROP TRIGGER IF EXISTS tg_pts_counters_epoch ON ab_im.pts_counters;
DROP FUNCTION IF EXISTS ab_im.bump_stream_epoch_on_reset();
ALTER TABLE ab_im.pts_counters DROP COLUMN IF EXISTS stream_epoch;
