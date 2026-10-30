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
