ALTER TABLE device_token_key_retirement_freeze
    ADD pending_mutation_ids set<uuid>;

ALTER TABLE device_token_endpoint_aggregate
    ADD last_mutation_intent_id uuid;

CREATE TABLE IF NOT EXISTS device_token_endpoint_mutation_intent (
    intent_id uuid PRIMARY KEY,
    phase text,
    payload blob
);

CREATE TABLE IF NOT EXISTS device_token_endpoint_mutation_intent_by_scope (
    tenant_id uuid,
    app_id bigint,
    key_version bigint,
    intent_id uuid,
    PRIMARY KEY ((tenant_id, app_id, key_version), intent_id)
);
