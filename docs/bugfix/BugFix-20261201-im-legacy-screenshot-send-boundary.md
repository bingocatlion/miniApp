# 兼容截图通知迁入 IM 基座

`messages.sendScreenshotNotification` 的请求校验和服务消息编码原先由 `mp-server` 提供。现在兼容宿主使用 `mp-im::routing::send::screenshot`，从同一个入口生成目标、服务更新和幂等回执。宿主提供消息事务、发布、会话快照和审计。 [共享实现](../../crates/mp-im/src/routing/send/screenshot.rs) [宿主接线](../../crates/mp-server/src/messaging/message_ops_handlers/send.rs)

共享入口保留频道拒绝、正数回复 ID 和非零 `random_id` 校验。发送方更新继续带出站标记，截图服务动作与引用保留在回执内。首次提交写入发送方和收件方更新，重试返回原消息 ID 和零 SEQ。

频道拒绝用例在未实现桩上实际失败。新增 PostgreSQL 合同校验真实事务重试，核对消息行、双方 PTS、outbox 和发布次数。原回滚用例继续验证失败事务没有写入。 [PostgreSQL 合同](../../crates/mp-server/tests/im_send_media_channel_postgres_test.rs)

真实 Redis 下共享 IM 和网关通过 886 项，兼容宿主消息回归通过 304 项。PostgreSQL 17.12 的发送事务 19 项及媒体频道 12 项在隔离进程中全部通过，含新增的截图幂等用例。基础 `mp-im/server` 锁定检查、迁移依赖边界和 13 项 OpenSpec 严格校验通过。
