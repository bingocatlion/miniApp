CREATE TABLE IF NOT EXISTS user_contacts (
    owner_user_id BIGINT NOT NULL,
    contact_user_id BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (owner_user_id, contact_user_id)
);

CREATE INDEX IF NOT EXISTS idx_user_contacts_contact_user_id
    ON user_contacts (contact_user_id);
