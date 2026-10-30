CREATE TABLE IF NOT EXISTS matchmaking (
    id BIGSERIAL PRIMARY KEY,
    title VARCHAR(255) NOT NULL,
    game VARCHAR(100) NOT NULL,
    mode VARCHAR(100),
    rank VARCHAR(100),
    start_time TIMESTAMPTZ,
    total_seats INTEGER NOT NULL CHECK (total_seats >= 1),
    filled_seats INTEGER NOT NULL DEFAULT 1 CHECK (filled_seats >= 0),
    chat_id BIGINT NOT NULL,
    message_id BIGINT NOT NULL,
    status VARCHAR(32) NOT NULL DEFAULT 'waiting',
    creator_id BIGINT NOT NULL,
    template_id BIGINT,
    metadata JSONB,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (chat_id, message_id)
);

CREATE INDEX IF NOT EXISTS idx_matchmaking_chat_id ON matchmaking (chat_id);
CREATE INDEX IF NOT EXISTS idx_matchmaking_creator_id ON matchmaking (creator_id);
CREATE INDEX IF NOT EXISTS idx_matchmaking_status ON matchmaking (status);
CREATE INDEX IF NOT EXISTS idx_matchmaking_game ON matchmaking (game);
CREATE INDEX IF NOT EXISTS idx_matchmaking_start_time ON matchmaking (start_time);
CREATE INDEX IF NOT EXISTS idx_matchmaking_updated_at ON matchmaking (updated_at DESC);
