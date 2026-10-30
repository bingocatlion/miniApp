-- Authorization-policy state, audit rows, and event outbox rows share the
-- policy-scope aggregate partition. Event views are the native delivery locators.
CREATE TABLE IF NOT EXISTS authorization_policy_aggregate (
    tenant_id uuid,
    app_id bigint,
    user_id bigint,
    row_kind text,
    record_id uuid,
    authorization_ttl_days int,
    version bigint,
    updated_at timestamp,
    updated_by_session_id uuid,
    repair_pending boolean,
    repair_version bigint,
    repair_lease_owner text,
    repair_lease_token uuid,
    repair_lease_expires_at timestamp,
    old_ttl_days int,
    new_ttl_days int,
    policy_version bigint,
    actor_session_id uuid,
    occurred_at timestamp,
    policy_event_id uuid,
    policy_event_status text,
    policy_event_retry_count int,
    policy_event_next_attempt_at timestamp,
    policy_event_due_shard tinyint,
    policy_event_lease_owner text,
    policy_event_lease_token uuid,
    policy_event_lease_expires_at timestamp,
    policy_event_last_error text,
    policy_event_delivered_at timestamp,
    policy_event_due_at timestamp,
    PRIMARY KEY ((tenant_id, app_id, user_id), row_kind, record_id)
);

CREATE MATERIALIZED VIEW IF NOT EXISTS authorization_policy_event_by_id AS
    SELECT * FROM authorization_policy_aggregate
    WHERE policy_event_id IS NOT NULL AND tenant_id IS NOT NULL AND app_id IS NOT NULL
      AND user_id IS NOT NULL AND row_kind IS NOT NULL AND record_id IS NOT NULL
    PRIMARY KEY ((policy_event_id), tenant_id, app_id, user_id, row_kind, record_id);

CREATE MATERIALIZED VIEW IF NOT EXISTS authorization_policy_event_due AS
    SELECT * FROM authorization_policy_aggregate
    WHERE policy_event_due_shard IS NOT NULL AND tenant_id IS NOT NULL AND app_id IS NOT NULL
      AND user_id IS NOT NULL AND row_kind IS NOT NULL AND record_id IS NOT NULL
    PRIMARY KEY ((policy_event_due_shard), tenant_id, app_id, user_id, row_kind, record_id);
