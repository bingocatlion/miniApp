-- 管理操作日志表
-- 记录频道/群组的管理员操作（封禁、修改权限、删除消息等）
CREATE TABLE IF NOT EXISTS admin_logs (
    id BIGSERIAL PRIMARY KEY,
    app_id BIGINT NOT NULL DEFAULT 0,
    peer_id BIGINT NOT NULL,
    peer_type VARCHAR(20) NOT NULL,
    admin_id BIGINT NOT NULL,
    action VARCHAR(100) NOT NULL,
    action_data JSONB,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_admin_logs_app_peer ON admin_logs(app_id, peer_id, peer_type);
CREATE INDEX IF NOT EXISTS idx_admin_logs_created_at ON admin_logs(created_at);
