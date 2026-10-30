CREATE TABLE IF NOT EXISTS device_profile_records (
    tenant_id uuid,
    app_id bigint,
    user_id bigint,
    device_id bigint,
    platform text,
    device_model text,
    system_version text,
    app_version text,
    locale text,
    capabilities text,
    created_at timestamp,
    last_seen_at timestamp,
    version bigint,
    PRIMARY KEY ((tenant_id, app_id, user_id), device_id)
) WITH CLUSTERING ORDER BY (device_id ASC);
