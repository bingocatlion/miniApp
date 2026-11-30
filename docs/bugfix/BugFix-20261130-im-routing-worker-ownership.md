# IM 投递组件释放后回收后台任务

兼容网关创建排序管理器时启动周期清理。旧离线队列还会启动清理与重试任务。Tokio 的 JoinHandle 释放时会让任务继续运行，旧组件持有的队列及计数器也会留在进程内。

## 实现

- 把投递模型、排序去重、离线队列及已有属性测试迁到 `mp-im/routing`。基础 `server` feature 提供这三个模块，Actix 消息适配随 `websocket` 启用。
- 排序管理器和离线队列释放时取消周期任务。离线队列在启动任务前恢复持久数据。
- 兼容入口通过 `OfflineMessageStore` 适配现有消息仓储，保留原构造入口。持久化字段、优先级、重试和确认语义沿用原契约。
- 同步 RPC 在 `routing::tenant_scope` 验证已认证账号、租户与宿主后调用映射查询。平台适配器继续提供映射和仓储错误转换。

## 验证

- 排序测试先在兼容入口复现 `ordering worker should stop when its owner is dropped: Elapsed(())`。迁移并接入回收后通过。
- 离线测试先复现 `offline workers should stop when their owner is dropped: Elapsed(())`。取消清理和重试两个任务后通过。
- `mp-im/server` 单测通过 545 项，含七项排序与离线属性测试。
- `cargo check -p mp-im --features server` 通过。该 feature 的生产依赖排除 Actix 和 `mp-server`。
- 独立网关单测通过 646 项，另用隔离 Redis 单独通过 1 项并发回归。
- 兼容入口单测通过 45 项，覆盖平台仓储恢复后确认、路由及租户范围拒绝。原生 SDK 经本地 OAuth 和 WSS 在线互发 2 条，断线补齐 5 条，PTS 增量为 5。检查回执为 `01a22a79-1258-7010-a426-2af8a04458c9`。
- 应用范围静态合同 7 项和 PostgreSQL 租户隔离合同 9 项通过。实库覆盖请求范围、RLS 及事务退出后的租户状态。
- `mp-server` 的 `im,scylla-backend` 组合编译通过，零告警。
