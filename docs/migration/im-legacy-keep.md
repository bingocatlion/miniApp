# IM 编译依赖的暂留文件（f2 → f5）

`backend-copy-plan.md` §2 把下列文件标为 delete，但 `messaging/**`（`im` 门控，§2.6 规定 P0 不动）在编译上依赖它们。
f2 任务 2.2 / 2.5 要求 `cargo check -p mp-server --features im` 通过，因此这些文件先从上游恢复，整文件只在 `im`
（Scylla 实现为 `scylla-backend` + `im`）下编译，任何 feature 组合都不挂载为 HTTP 路由。默认构建不含这些文件的代码。

f5 任务 1.4 删除 messaging 社交 handler 时，同步删除本清单全部文件，并删除本文件。

| 文件 | 门控 | 被谁依赖 |
|---|---|---|
| `crates/mp-server/src/services/billing.rs` | im | `messaging/integration.rs`（配额服务） |
| `crates/mp-server/src/services/billing_checker.rs` | im | `messaging/{protocol_server,message_ops_handlers,file_gateway_handlers,channel_handlers}.rs` |
| `crates/mp-server/src/api/assistant.rs` | im | `messaging/bot_assistant_handlers.rs` |
| `crates/mp-server/src/api/billing.rs` | im | `messaging/integration.rs` 测试 |
| `crates/mp-server/src/repository/diesel_impl/{admin_bot_account,contact,contact_request,feed_interaction,join_request,matchmaking,matchmaking_template}.rs` | im | messaging 社交 handler 的仓储 |
| `crates/mp-server/src/repository/scylla_impl/{admin_bot_account,channel,chat,contact,feed_interaction,forum_topic,join_request,matchmaking}.rs` | scylla-backend + im | 同上（Scylla 实现） |

## f2 任务 6.15 增补

- `crates/mp-server/src/schema_im.rs` 末尾的 `matchmaking`、`matchmaking_templates` 是编译占位（ADR-0007 不建这两张表，查询会在运行时失败），由 `scripts/migrate/gen-diesel-schema.mjs` 的 `LEGACY_SHIMS` 生成。
- `cfg(any())` 屏蔽的用例：`db_connection_test` 的 `test_diesel_matchmaking_repository_{roundtrip,search_and_bounds}`、`im_alignment_repository_postgres_contract_test` 的 `c04_new_users_get_a_subject_and_ab_defaults_without_a_core_tenant_row`（ADR-0007：`users` 留在 public，无 IM 列）。
- 以上由 f5 任务 1.4 一并删除。

## 迁移收尾增补（2026-11-02）

- `cfg(any())` 屏蔽 `p2p_mailbox_schema_contract_test::p2p_mailbox_schema_is_consistent_across_sql_backends`：ADR-0001 不迁移 public 下的 `p2p_mailbox_items`，由 f5 任务 7.1 以 `ab_im_p2p` 重建，届时按新迁移改写本用例并解除屏蔽。
- im 测试的验收命令必须让共享测试库带上 im 迁移：`MP_TEST_ENV_MIGRATE=1 MP_TEST_ENV_MIGRATE_IM=1 scripts/migrate/test-env.sh run -- scripts/test/run-cargo-test-strict.sh --label mp-server-im -- cargo test -p mp-server --features im --no-fail-fast`。`db_connection_test` 的社交仓储用例（chats、channels、forum topics、contacts、join requests）与 `device_profile_repository_postgres_contract_test` 直接使用 `DATABASE_URL` 的共享库。

