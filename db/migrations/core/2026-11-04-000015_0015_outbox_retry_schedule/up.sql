-- Durable retry schedule for the generic outbox relay (f2 task 11.2).
ALTER TABLE mp_search.search_outbox
  ADD COLUMN next_attempt_at timestamptz NOT NULL DEFAULT now();
CREATE INDEX ix_search_outbox_due
  ON mp_search.search_outbox(next_attempt_at, id)
  WHERE processed_at IS NULL;

ALTER TABLE mp_analytics.analytics_outbox
  ADD COLUMN attempts int NOT NULL DEFAULT 0,
  ADD COLUMN next_attempt_at timestamptz NOT NULL DEFAULT now();
CREATE INDEX ix_analytics_outbox_due
  ON mp_analytics.analytics_outbox(next_attempt_at, id)
  WHERE flushed_at IS NULL;
