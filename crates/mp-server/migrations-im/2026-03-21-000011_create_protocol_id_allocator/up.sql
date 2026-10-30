CREATE TABLE IF NOT EXISTS protocol_id_allocators (
    peer_type VARCHAR(32) PRIMARY KEY,
    next_id BIGINT NOT NULL,
    min_id BIGINT NOT NULL,
    max_id BIGINT NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT chk_protocol_id_allocator_bounds CHECK (min_id <= next_id AND next_id <= max_id + 1)
);

CREATE TABLE IF NOT EXISTS protocol_user_id_mappings (
    user_uuid UUID PRIMARY KEY, -- f2 task 2.6: no FK; users.id is already BIGINT when the im set runs (table dropped by 2026-04-14-000021_user_id_uuid_to_bigint_im)
    protocol_user_id BIGINT NOT NULL UNIQUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT chk_protocol_user_id_range CHECK (protocol_user_id BETWEEN 1 AND 1099511627775)
);

INSERT INTO protocol_id_allocators (peer_type, next_id, min_id, max_id, updated_at)
VALUES
    ('user', 1, 1, 1099511627775, NOW()),
    ('chat', 1, 1, 999999999999, NOW()),
    ('channel', 1, 1, 997852516352, NOW()),
    ('secret_chat', -2147483648, -2147483648, 2147483647, NOW())
ON CONFLICT (peer_type) DO NOTHING;
