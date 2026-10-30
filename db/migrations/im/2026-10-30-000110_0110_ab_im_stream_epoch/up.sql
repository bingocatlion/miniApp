-- S4-C13 (P2-IM, 2026-10-27): pts_counters.stream_epoch (D8). UakWeb can reset a counter (counter_value = 0,
-- DieselUpdatesBackend::reset_counter); every reset bumps the monotonic stream_epoch so snapshot/difference state
-- taken before the reset is recognisably stale (03-sync). The bump is enforced in the database, so every writer
-- (reset_counter, ops repair, future backends) gets it; the epoch never decreases (guard_monotonic).
ALTER TABLE ab_im.pts_counters ADD COLUMN stream_epoch integer NOT NULL DEFAULT 0;

CREATE OR REPLACE FUNCTION ab_im.bump_stream_epoch_on_reset()
RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.counter_value < OLD.counter_value AND NEW.stream_epoch <= OLD.stream_epoch THEN
    NEW.stream_epoch := OLD.stream_epoch + 1;
  END IF;
  RETURN NEW;
END $$;
COMMENT ON FUNCTION ab_im.bump_stream_epoch_on_reset() IS 'A pts counter that moves backwards (reset) starts a new stream epoch (S4-C13, D8).';
-- BEFORE triggers fire in name order: the bump (tg_pts_counters_epoch) runs before the guard (tg_pts_counters_monotonic).
CREATE TRIGGER tg_pts_counters_epoch BEFORE UPDATE ON ab_im.pts_counters FOR EACH ROW
  EXECUTE FUNCTION ab_im.bump_stream_epoch_on_reset();
CREATE TRIGGER tg_pts_counters_monotonic BEFORE UPDATE ON ab_im.pts_counters FOR EACH ROW
  EXECUTE FUNCTION ab_platform.guard_monotonic('stream_epoch');
