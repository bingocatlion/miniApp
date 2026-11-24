ALTER TABLE mp_search.index_state
  ADD COLUMN applied_generation bigint NOT NULL DEFAULT 0,
  ADD COLUMN switch_generation bigint,
  ADD COLUMN switch_previous bigint,
  ADD COLUMN switch_checkpoint bigint,
  ADD COLUMN switch_rollback boolean NOT NULL DEFAULT false,
  ADD COLUMN last_rebuild_error text;

ALTER TABLE mp_search.index_state ADD CONSTRAINT search_rebuild_switch_complete
  CHECK (num_nonnulls(switch_generation, switch_previous, switch_checkpoint) IN (0, 3)
    AND (NOT switch_rollback OR switch_generation IS NOT NULL)) NOT VALID;

CREATE TABLE mp_search.retired_index (
  tenant_id uuid NOT NULL,
  "index" text NOT NULL,
  generation bigint NOT NULL,
  delete_after timestamptz NOT NULL,
  PRIMARY KEY (tenant_id, "index", generation)
);
CREATE INDEX ix_retired_search_index_due ON mp_search.retired_index (delete_after);
