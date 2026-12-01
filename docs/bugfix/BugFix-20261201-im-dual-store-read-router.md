# 规范信封与原生消息读取共用路由

`mp-im::routing::envelope_read::EnvelopeReadRouter` 统一选择 `messages.getDialogs`、`messages.getHistory`、`messages.getPeerDialogs` 和 `messages.readHistory` 的处理器。兼容宿主继续装配实际的 PostgreSQL 信封仓储与 ScyllaDB 原生仓储。单存储部署沿用各自的装配入口。 [共享路由](../../crates/mp-im/src/routing/envelope_read.rs) [兼容宿主](../../crates/mp-server/src/messaging/protocol_server.rs)

经认证的 Wire2 V2 连接可以按规范会话坐标读取。历史坐标使用完整的 64 位值，显式的 `still_unread=0` 仍选择规范已读处理器。私聊引用带 `session_ref` 时交由规范处理器核对选择器冲突，单纯的群聊及频道选择器按原生行为执行。格式错误的规范请求在选择存储前返回解码错误。兼容入口使用原方法编号和超时。

契约通过 Noise 握手建立旧版与 V2 两种连接，并走 `MessageServer` 的已认证 RPC 分派。测试先触发未实现桩，再核对四种方法的选择规则及原始载荷。专用 G2 的 `im-scylla` 作业增加一条真实 PostgreSQL、ScyllaDB、SDK 与 WSS 联调。 [独立契约](../../crates/mp-im/tests/envelope_read_router_contract.rs) [G2 配置](../../.github/workflows/im-g2.yml)

共享 IM 与独立网关套件使用真实 Redis，通过 898 项。`mp-im/server`、兼容宿主双存储构建和 WSS 合同测试目标通过编译检查。独立迁移依赖边界、21 项 CI 配置合同及 13 项 OpenSpec 校验通过。

提交 `aebb9bc2` 的七项远端 G2 及独立网关镜像作业均通过。`im-scylla` 实际执行 `should_read_bound_im_timelines_with_scylla_repositories`，1 项通过、0 项跳过。 [双库 WSS 作业](https://github.com/bingocatlion/miniApp/actions/runs/46597731061/job/142470947013) [独立网关镜像](https://github.com/bingocatlion/miniApp/actions/runs/46597731055)
