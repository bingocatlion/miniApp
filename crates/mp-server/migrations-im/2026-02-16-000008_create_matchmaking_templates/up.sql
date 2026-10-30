CREATE TABLE IF NOT EXISTS matchmaking_templates (
    id BIGSERIAL PRIMARY KEY,
    title VARCHAR(255) NOT NULL,
    game VARCHAR(100) NOT NULL,
    mode VARCHAR(100),
    rank VARCHAR(100),
    total_seats INTEGER NOT NULL,
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    source_matchmaking_id BIGINT,
    metadata JSONB,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_matchmaking_templates_enabled
    ON matchmaking_templates (enabled);
CREATE INDEX IF NOT EXISTS idx_matchmaking_templates_game
    ON matchmaking_templates (game);
