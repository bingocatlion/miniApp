# 独立 IM 宿主 OAuth feature 门禁复验

Rust CI 夹具原先要求 `miniapp-sdk-oauth` 代码块在挂载 authorize 和 token 后立即结束。用户信息和原生账号入口进入同一个受控块后，原断言在合法配置上失败。新断言检查四个挂载各出现一次且都在该 feature 块内，并检查 Open 面授权管理入口的同一 feature 条件。小程序授权策略、令牌兑换与刷新继续由 `mp-miniapp` 提供，相关断言一并保留。 [CI 测试](../../scripts/ci/rust-ci-fixtures.test.mjs) · [路由装配](../../crates/mp-server/src/surfaces/mod.rs)

本地 Rust CI 夹具 18/18 通过。隔离副本移除 feature 条件或将 userinfo 移到条件之外时，各自明确失败。实际 `cargo tree` 依赖门禁通过，覆盖 PostgreSQL IM 宿主、独立网关、合并 IM 工作区和小程序平台构建。 [依赖边界脚本](../../scripts/test/im-host-dependency-boundary.sh)

便携配置的并行路由测试首次失败时，HTTP 请求已正确收到 404，但另一项测试在进程全局目录注册了模拟 `oauth.token`。相同测试二进制在单线程调用时通过。路由清单断言改为启动独立的 `mp-server routes --json`，同时验证小程序用户信息、原生账号、Open 授权管理与 IM 自身设备入口。便携组合 `diesel-backend,im` 的 Rust 路由测试 4/4 通过，四线程重复 12 次，48 项检查全部通过。已有小程序平台构建的 CLI 返回预期的九项 OAuth 和 Open 授权路由。 [路由验收](../../crates/mp-server/tests/surface_chains_test.rs)

全体脚本测试从 119/121 提升到 120/121，剩余失败是 `0015_outbox_retry_schedule` 已有索引的扩展式迁移断言。F5 仍跟踪真机、双设备联调和性能基线的评审。 [迁移检查](../../scripts/migrate/expand-only.test.mjs) · [F5 任务清单](../../openspec/changes/f5-im-p2p-runtime/tasks.md)
