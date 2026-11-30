# IM 兼容路由释放后回收队列清理任务

兼容路由创建了周期清理任务。路由释放时直接释放 Tokio JoinHandle，任务继续持有队列和统计状态。

## 实现

- 将收件人解析、投递调度、排序去重、队列和统计迁入 `mp-im/routing/router.rs`。原平台构造入口仍接受连接管理器、权限服务和协议服务。
- 宿主适配器将账号映射、角色订阅、消息授权与 Wire2 广播放入 `MessageRouterHost`。共享路由把频道主题中的应用 ID 同时传给发送权限和频道投递。
- 最后一个共享路由实例释放时取消周期清理。`message.route` 与 `offline.queue` 继续使用原字段和标签。路由的 DEBUG 入口记录消息 ID 和类型。

## 验证

- 迁移前回归报告 `queue cleanup should stop when its router is dropped: Elapsed(())`。迁移并取消任务后，路由套件 9 项通过。
- 基础 feature 的 554 项单测和编译检查通过。独立网关套件 655 项通过，另用隔离 Redis 单独通过 1 项并发回归。
- 平台兼容入口的 24 项连接、路由和服务装配测试通过。角色别名去重、发送权限拒绝、接收权限按映射账号核验和待排序消息 ID 均通过。
- `mp-im/server` 的生产依赖图排除 Actix 和 `mp-server`。
- 实际 PostgreSQL、Redis 与 JetStream 上的兼容合同通过 5 项。双宿主 WSS 在线互发 2 条，断线补齐 5 条，PTS 增量为 5。检查回执为 `01a22a89-e2e9-7371-9ad2-522864876f52`。
- `mp-server --features im,scylla-backend` 编译检查通过，零告警。
