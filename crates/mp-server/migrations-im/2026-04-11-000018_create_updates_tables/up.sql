-- Updates 系统核心表（PTS/QTS/SEQ 消息同步）
-- 所有 partition_key 列使用 base64url 编码的 UpdatePartitionKey 紧凑二进制

-- 1) PTS 计数器
CREATE TABLE IF NOT EXISTS pts_counters (
    partition_key   VARCHAR(128) NOT NULL PRIMARY KEY,
    shard_id        INT NOT NULL DEFAULT 0,
    counter_value   BIGINT NOT NULL DEFAULT 0,
    client_last_pts BIGINT NOT NULL DEFAULT 0,
    client_last_date BIGINT NOT NULL DEFAULT 0,
    server_deleted_pts BIGINT NOT NULL DEFAULT 0,
    last_write_time  BIGINT NOT NULL DEFAULT 0,
    message_count    BIGINT NOT NULL DEFAULT 0,
    last_check_time  BIGINT NOT NULL DEFAULT 0,
    last_update_time BIGINT NOT NULL DEFAULT 0
);
CREATE INDEX idx_pts_shard ON pts_counters(shard_id);
CREATE INDEX idx_pts_last_check ON pts_counters(last_check_time);

-- 2) SEQ 计数器
CREATE TABLE IF NOT EXISTS seq_counters (
    partition_key    VARCHAR(128) NOT NULL PRIMARY KEY,
    shard_id         INT NOT NULL DEFAULT 0,
    counter_value    BIGINT NOT NULL DEFAULT 0,
    last_update_time BIGINT NOT NULL DEFAULT 0,
    last_cleanup_time BIGINT NOT NULL DEFAULT 0
);
CREATE INDEX idx_seq_shard ON seq_counters(shard_id);
CREATE INDEX idx_seq_last_cleanup ON seq_counters(last_cleanup_time);

-- 3) QTS 计数器
CREATE TABLE IF NOT EXISTS qts_counters (
    partition_key         VARCHAR(128) NOT NULL PRIMARY KEY,
    shard_id              INT NOT NULL DEFAULT 0,
    counter_value         BIGINT NOT NULL DEFAULT 0,
    client_last_qts       BIGINT NOT NULL DEFAULT 0,
    client_last_date      BIGINT NOT NULL DEFAULT 0,
    client_confirmed_max_qts BIGINT NOT NULL DEFAULT 0,
    server_deleted_qts    BIGINT NOT NULL DEFAULT 0,
    last_check_time       BIGINT NOT NULL DEFAULT 0,
    last_update_time      BIGINT NOT NULL DEFAULT 0
);
CREATE INDEX idx_qts_shard ON qts_counters(shard_id);
CREATE INDEX idx_qts_last_check ON qts_counters(last_check_time);

-- 4) PTS 消息日志
CREATE TABLE IF NOT EXISTS pts_messages (
    partition_key VARCHAR(128) NOT NULL,
    pts           BIGINT NOT NULL,
    app_id        BIGINT NOT NULL,
    user_id       BIGINT NOT NULL,
    device_id     BIGINT NOT NULL DEFAULT 0,
    seq           BIGINT NOT NULL DEFAULT 0,
    message_data  BYTEA NOT NULL,
    created_at    BIGINT NOT NULL,
    PRIMARY KEY (partition_key, pts)
);

-- 5) QTS 消息日志
CREATE TABLE IF NOT EXISTS qts_messages (
    partition_key VARCHAR(128) NOT NULL,
    qts           BIGINT NOT NULL,
    app_id        BIGINT NOT NULL,
    user_id       BIGINT NOT NULL,
    device_id     BIGINT NOT NULL DEFAULT 0,
    seq           BIGINT NOT NULL DEFAULT 0,
    message_data  BYTEA NOT NULL,
    created_at    BIGINT NOT NULL,
    PRIMARY KEY (partition_key, qts)
);

-- 6) 频道消息日志（channel PTS）
CREATE TABLE IF NOT EXISTS channel_pts_messages (
    partition_key VARCHAR(128) NOT NULL,
    pts           BIGINT NOT NULL,
    app_id        BIGINT NOT NULL,
    channel_id    BIGINT NOT NULL,
    device_id     BIGINT NOT NULL DEFAULT 0,
    seq           BIGINT NOT NULL DEFAULT 0,
    message_data  BYTEA NOT NULL,
    created_at    BIGINT NOT NULL,
    PRIMARY KEY (partition_key, pts)
);

-- 7) SEQ 投递队列（FIFO 暂存）
CREATE TABLE IF NOT EXISTS seq_queue (
    id            BIGSERIAL PRIMARY KEY,
    partition_key VARCHAR(128) NOT NULL,
    seq           BIGINT NOT NULL,
    app_id        BIGINT NOT NULL,
    user_id       BIGINT NOT NULL,
    device_id     BIGINT NOT NULL DEFAULT 0,
    message_data  BYTEA NOT NULL,
    expires_at    BIGINT NOT NULL,
    created_at    BIGINT NOT NULL
);

-- 8) 清理任务表
CREATE TABLE IF NOT EXISTS cleanup_tasks (
    id             VARCHAR(128) PRIMARY KEY,
    partition_key  VARCHAR(128) NOT NULL,
    task_type      VARCHAR(32) NOT NULL,
    status         VARCHAR(16) NOT NULL DEFAULT 'pending',
    confirmed_qts  BIGINT,
    retry_count    INT NOT NULL DEFAULT 0,
    next_retry_at  BIGINT,
    created_at     BIGINT NOT NULL,
    updated_at     BIGINT NOT NULL
);
CREATE INDEX idx_cleanup_status_created ON cleanup_tasks(status, created_at);

-- 9) 设备推送进度表
CREATE TABLE IF NOT EXISTS push_progress (
    partition_key VARCHAR(128) NOT NULL PRIMARY KEY,
    last_seq      BIGINT NOT NULL DEFAULT 0,
    updated_at    BIGINT NOT NULL
);
