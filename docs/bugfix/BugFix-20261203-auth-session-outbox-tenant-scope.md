# BF-20261203-F3-AUTH-10 会话撤销 outbox 的租户上下文

受限身份登录撤销一条确实存在的授权会话时，`revoke_current_session_with_outbox` 返回 `false`。首次加入受限角色回归后在该断言复现。旧写入打开了普通事务，RLS 看不到有效租户，导致撤销和两条通知都未落库。

撤销和两条投递意图共用一个 `TenantTx::run`。迁移 `0079` 提供精确归属解析和受限的跨租户认领入口。事件确认与发布失败均走目标租户事务，并按应用、事件、持有方及认领令牌校验。原始刷新记录清除后，已落库的投递意图仍可独立读出和交付。

本地 Docker PG17 通过三个仓储的全部方法谓词合同，以及数据库池耗尽、租约过期与重新认领、错误应用与旧令牌拒绝等回归。共运行五套合同，23 项通过。 [租户谓词清单](../migration/tenant-predicate-backlog.md)

PG17 与 NATS JetStream 的双节点合同验证了发布失败后的持久化重试，以及恢复发布后仅关闭目标会话。合同通过当前迁移链建库。 [双节点运行脚本](../../crates/mp-server/scripts/auth-session-outbox-postgres-nats-docker-test.sh)

重启合同由 `mp-migrate` 在新库应用 80 条核心迁移及角色、RLS，再由同一受限服务登录在三个独立进程中完成写入、发布失败和恢复投递。并行工作区产物曾引入不属于当前源码的协议字段，采用独立的 `CARGO_TARGET_DIR` 后重建并通过。 [重启运行脚本](../../crates/mp-server/scripts/auth-session-outbox-postgres-process-restart-nats-docker-test.sh)
