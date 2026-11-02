-- SDK Updates v003: 为状态表补齐 app_id 隔离域
-- 目标：
-- 1) updates_state 从单行(id=1)升级为按 app_id 一行
-- 2) channel_pts_state 从单主键(channel_id)升级为复合主键(app_id, channel_id)

-- 迁移 updates_state
ALTER TABLE updates_state RENAME TO updates_state_v2_legacy;

CREATE TABLE updates_state (
    app_id      INTEGER PRIMARY KEY,
    pts         INTEGER NOT NULL DEFAULT 0,
    qts         INTEGER NOT NULL DEFAULT 0,
    date        INTEGER NOT NULL DEFAULT 0,
    seq         INTEGER NOT NULL DEFAULT 0,
    updated_at  INTEGER NOT NULL DEFAULT 0
);

INSERT INTO updates_state (app_id, pts, qts, date, seq, updated_at)
SELECT 0, pts, qts, date, seq, updated_at
FROM updates_state_v2_legacy
WHERE id = 1;

DROP TABLE updates_state_v2_legacy;

-- 迁移 channel_pts_state
ALTER TABLE channel_pts_state RENAME TO channel_pts_state_v2_legacy;

CREATE TABLE channel_pts_state (
    app_id      INTEGER NOT NULL DEFAULT 0,
    channel_id  INTEGER NOT NULL,
    pts         INTEGER NOT NULL DEFAULT 0,
    updated_at  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (app_id, channel_id)
);

INSERT INTO channel_pts_state (app_id, channel_id, pts, updated_at)
SELECT 0, channel_id, pts, updated_at
FROM channel_pts_state_v2_legacy;

DROP TABLE channel_pts_state_v2_legacy;

CREATE INDEX IF NOT EXISTS idx_channel_pts_state_channel
    ON channel_pts_state(channel_id);
