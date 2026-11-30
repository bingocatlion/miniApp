# IM 编译依赖的暂留文件（f2 → f5）

`backend-copy-plan.md` §2 把下列文件标为 delete，但 `messaging/**`（`im` 门控，§2.6 规定 P0 不动）在编译上依赖它们。
f2 任务 2.2 / 2.5 要求 `cargo check -p mp-server --features im` 通过，因此这些文件先从上游恢复，整文件只在 `im`
（Scylla 实现为 `scylla-backend` + `im`）下编译，任何 feature 组合都不挂载为 HTTP 路由。默认构建不含这些文件的代码。

f5 任务 1.4 删除 messaging 社交 handler 时，同步删除本清单全部文件，并删除本文件。

| 文件 | 门控 | 被谁依赖 |
|---|---|---|
| `crates/mp-server/src/repository/diesel_impl/{admin_bot_account,contact,contact_request,join_request}.rs` | im | messaging 社交 handler 的仓储 |
| `crates/mp-server/src/repository/scylla_impl/{admin_bot_account,channel,chat,contact,forum_topic,join_request}.rs` | scylla-backend + im | 同上（Scylla 实现） |

频道与论坛入口退役后，网关启动已移除入群申请和论坛仓储注入。通用消息历史及补差仍使用既有频道、群聊与联系人仓储。

## f2 任务 6.15 增补

- `im_alignment_repository_postgres_contract_test` 的 c04 已按 ADR-0007 恢复。核心账号依赖 `public.tenants`，创建后保留平台开发者默认值，终端用户和 IM 映射表保持原有行数。 [回归记录](../bugfix/BugFix-20261130-retired-im-legacy-encryption.md)
- 匹配仓储、编译占位表、两项对应的停用数据库用例和助手入口已退役。 [回归记录](../bugfix/BugFix-20261130-retired-im-matchmaking.md)

## 迁移收尾增补（2026-11-02）

- im 测试的验收命令必须让共享测试库带上 im 迁移：`MP_TEST_ENV_MIGRATE=1 MP_TEST_ENV_MIGRATE_IM=1 scripts/migrate/test-env.sh run -- scripts/test/run-cargo-test-strict.sh --label mp-server-im -- cargo test -p mp-server --features im --no-fail-fast`。`db_connection_test` 的社交仓储用例（chats、channels、forum topics、contacts、join requests）与 `device_profile_repository_postgres_contract_test` 直接使用 `DATABASE_URL` 的共享库。

