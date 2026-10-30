CREATE TABLE IF NOT EXISTS user_blocked_users (
    owner_user_id BIGINT NOT NULL,
    blocked_user_id BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (owner_user_id, blocked_user_id)
);

CREATE INDEX IF NOT EXISTS idx_user_blocked_users_blocked_user_id
    ON user_blocked_users (blocked_user_id);

CREATE TABLE IF NOT EXISTS user_privacy_rules (
    owner_user_id BIGINT NOT NULL,
    privacy_key VARCHAR(64) NOT NULL,
    rule_order INT NOT NULL,
    rule_variant VARCHAR(64) NOT NULL,
    user_ids_json TEXT NULL,
    chat_ids_json TEXT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (owner_user_id, privacy_key, rule_order)
);

CREATE INDEX IF NOT EXISTS idx_user_privacy_rules_owner_key
    ON user_privacy_rules (owner_user_id, privacy_key);
