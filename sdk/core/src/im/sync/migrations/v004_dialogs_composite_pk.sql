-- SDK Updates v004: dialogs 表复合主键升级
-- 将 PRIMARY KEY 从 (peer_type, peer_id) 升级为 (app_id, peer_type, peer_id)
-- 支持多租户 app_id 隔离

ALTER TABLE dialogs RENAME TO dialogs_v3_legacy;

CREATE TABLE IF NOT EXISTS dialogs (
    app_id            INTEGER NOT NULL DEFAULT 0,
    peer_type         INTEGER NOT NULL,
    peer_id           INTEGER NOT NULL,
    top_message       INTEGER NOT NULL DEFAULT 0,
    read_inbox_max    INTEGER NOT NULL DEFAULT 0,
    read_outbox_max   INTEGER NOT NULL DEFAULT 0,
    unread_count      INTEGER NOT NULL DEFAULT 0,
    unread_mentions   INTEGER NOT NULL DEFAULT 0,
    unread_reactions  INTEGER NOT NULL DEFAULT 0,
    pts               INTEGER NOT NULL DEFAULT 0,
    folder_id         INTEGER NOT NULL DEFAULT 0,
    ttl_period        INTEGER,
    has_draft         INTEGER NOT NULL DEFAULT 0,
    pinned_order      INTEGER NOT NULL DEFAULT 0,
    is_pinned         INTEGER NOT NULL DEFAULT 0,
    is_unread_mark    INTEGER NOT NULL DEFAULT 0,
    notify_mute_until INTEGER,
    notify_settings   BLOB,
    updated_at        INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (app_id, peer_type, peer_id)
);

INSERT INTO dialogs (
    app_id, peer_type, peer_id, top_message,
    read_inbox_max, read_outbox_max, unread_count,
    unread_mentions, unread_reactions, pts, folder_id,
    ttl_period, has_draft, pinned_order, is_pinned,
    is_unread_mark, notify_mute_until, notify_settings, updated_at
)
SELECT
    app_id, peer_type, peer_id, top_message,
    read_inbox_max, read_outbox_max, unread_count,
    unread_mentions, unread_reactions, pts, folder_id,
    ttl_period, has_draft, pinned_order, is_pinned,
    is_unread_mark, notify_mute_until, notify_settings, updated_at
FROM dialogs_v3_legacy;

DROP TABLE dialogs_v3_legacy;

CREATE INDEX IF NOT EXISTS idx_dialogs_folder
    ON dialogs(app_id, folder_id, pinned_order DESC, updated_at DESC);

CREATE INDEX IF NOT EXISTS idx_dialogs_updated
    ON dialogs(app_id, updated_at DESC);
