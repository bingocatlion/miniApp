# R1 撤销完成事件进入 IM 网关复核

两个用户分别用 SDK 授权码换取用户令牌，并以这些令牌建立 Wire2 连接。一个用户主动撤销应用授权后，Auth 返回成功，真实 OAuth 撤销 worker 在 2 秒内没有向 IM 频道发布完成回执。新增合同复现 `committed revocation should appear on the IM notification channel: Elapsed(())`。

R1 同步写入 `consent_revoked` 完成任务。原 PostgreSQL 触发器和 Redis 转发查询均未包含该原因。迁移 0066 将它加入同一完成事件路径。worker 只转发已提交的任务 ID 和原因，网关收到通知后继续以 PostgreSQL 为授权依据。

接通通知后，已关闭连接的恢复请求返回 `RESUME_SESSION_STILL_ATTACHED`。原关闭路径先清除了连接身份，异步拆除阶段因此没有处理原恢复票据。共享网关在发送终态前、持有连接发送序列锁时撤销该连接的内存恢复票据。普通断线仍沿用现有的恢复状态保存方式。

新增撤销原因时应同时核对 PostgreSQL 完成触发器和 worker 的转发条件。网关验收应检查加密终态、WebSocket 关闭、旧凭据与恢复票据，以及仍有权限的并行连接。 [本机验收](../handoff/TASK-SNAPSHOT-2026-12-03-f5-r1-online-revocation.md)
