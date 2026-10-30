-- Create dialogs table with composite key (app_id, peer_type, peer_id)
CREATE TABLE IF NOT EXISTS dialogs (
    app_id BIGINT NOT NULL,
    peer_type VARCHAR(20) NOT NULL,
    peer_id BIGINT NOT NULL,
    top_message BIGINT DEFAULT 0,
    read_inbox_max BIGINT DEFAULT 0,
    unread_count INT DEFAULT 0,
    pts BIGINT DEFAULT 0,
    folder_id INT DEFAULT 0,
    pinned_order INT,
    notify_settings JSONB,
    notify_settings_from BIGINT,
    created_at TIMESTAMPTZ DEFAULT NOW(),
    updated_at TIMESTAMPTZ DEFAULT NOW(),
    deleted_at TIMESTAMPTZ,
    PRIMARY KEY (app_id, peer_type, peer_id)
);

-- Index for folder filtering and pinned dialogs query
CREATE INDEX IF NOT EXISTS idx_dialogs_folder_pinned 
ON dialogs(app_id, folder_id, pinned_order) 
WHERE pinned_order IS NOT NULL;

-- Index for updated_at sorting
CREATE INDEX IF NOT EXISTS idx_dialogs_updated_at 
ON dialogs(app_id, updated_at DESC) 
WHERE deleted_at IS NULL;
