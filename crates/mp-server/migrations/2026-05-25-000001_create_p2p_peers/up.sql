CREATE TABLE IF NOT EXISTS p2p_peers (
    app_id BIGINT NOT NULL,
    account_id BIGINT NOT NULL,
    device_id BIGINT NOT NULL,
    endpoint_id VARCHAR(128) NOT NULL,
    endpoint_ticket TEXT NOT NULL,
    relay_url TEXT NOT NULL,
    direct_addrs_json TEXT NOT NULL DEFAULT '[]',
    device_name VARCHAR(255) NOT NULL,
    platform VARCHAR(64) NOT NULL,
    updated_at BIGINT NOT NULL,
    expires_at BIGINT NOT NULL,
    web_relay_only BOOLEAN NOT NULL DEFAULT FALSE,
    PRIMARY KEY (app_id, account_id, device_id)
);

CREATE INDEX IF NOT EXISTS idx_p2p_peers_account
    ON p2p_peers(app_id, account_id, expires_at);

CREATE INDEX IF NOT EXISTS idx_p2p_peers_endpoint
    ON p2p_peers(app_id, account_id, device_id, endpoint_id);
