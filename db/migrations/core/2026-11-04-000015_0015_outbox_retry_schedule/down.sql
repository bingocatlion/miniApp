DROP INDEX IF EXISTS mp_analytics.ix_analytics_outbox_due;
ALTER TABLE mp_analytics.analytics_outbox
  DROP COLUMN IF EXISTS next_attempt_at,
  DROP COLUMN IF EXISTS attempts;

DROP INDEX IF EXISTS mp_search.ix_search_outbox_due;
ALTER TABLE mp_search.search_outbox
  DROP COLUMN IF EXISTS next_attempt_at;
