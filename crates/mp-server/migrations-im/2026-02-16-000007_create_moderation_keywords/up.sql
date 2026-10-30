CREATE TABLE IF NOT EXISTS moderation_keywords (
    id BIGSERIAL PRIMARY KEY,
    tenant_id UUID NOT NULL,
    keyword VARCHAR(255) NOT NULL,
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    version BIGINT NOT NULL DEFAULT 1,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_moderation_keywords_tenant
    ON moderation_keywords (tenant_id);
CREATE INDEX IF NOT EXISTS idx_moderation_keywords_tenant_enabled
    ON moderation_keywords (tenant_id, enabled);
CREATE UNIQUE INDEX IF NOT EXISTS idx_moderation_keywords_tenant_keyword_lower
    ON moderation_keywords (tenant_id, LOWER(keyword));
