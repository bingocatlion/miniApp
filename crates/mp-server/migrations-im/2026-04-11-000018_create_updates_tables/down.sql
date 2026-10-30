-- Rollback: 删除 Updates 系统核心表

DROP TABLE IF EXISTS push_progress;
DROP TABLE IF EXISTS cleanup_tasks;
DROP TABLE IF EXISTS seq_queue;
DROP TABLE IF EXISTS channel_pts_messages;
DROP TABLE IF EXISTS qts_messages;
DROP TABLE IF EXISTS pts_messages;
DROP TABLE IF EXISTS qts_counters;
DROP TABLE IF EXISTS seq_counters;
DROP TABLE IF EXISTS pts_counters;
