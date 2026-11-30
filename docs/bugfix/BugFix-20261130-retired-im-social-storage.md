# 退役 IM 社交仓储与历史数据保留

旧入口退役后，兼容宿主仍编译机器人账号、联系人申请、入群申请和论坛仓储。Scylla 共享快照曾把部分旧数据解码成 Rust 类型。重写快照时，旧对象携带的扩展字段会丢失。

## 实现

- 移除退役仓储、工厂、观测包装和对应的编译表绑定。历史 PostgreSQL 与 CQL 迁移继续保留。
- 既有 Scylla 快照通过原始 JSON 保存旧入群申请、论坛对象与论坛计数器。新建快照提供前一版本需要的三个字段，便于滚动升级期间旧节点继续读取。
- 兼容入口通过 `mp_im::routing::topic::ChannelTopic` 解析频道主题。按 D10 的依赖例外保留 PostgreSQL 联系人仓储和 ScyllaDB 的群聊、频道与联系人仓储。现行消息权限、写入、历史和补差依赖这些实现。
- PostgreSQL 的成员、联系人、隐私和屏蔽回归复用已迁移的隔离数据库。仓储验收使用历史状态作为只读夹具，对活动链路继续断言。
- 管理权限资源和已退役进程角色的负向合同改用集成测试入口。保留匹配迁移收尾与 ADR-0007 的核心账号 C04 证据。 [匹配退役](BugFix-20261130-retired-im-matchmaking.md) · [账号 C04](BugFix-20261130-retired-im-legacy-encryption.md)

## 验证

- 历史快照夹具先复现 JSON 扩展字段丢失。新快照夹具另行复现 `next_topic_id` 缺失，先报出 `Null` 与 `Number(1)` 不相等。两项随后通过。
- PG17.12、Redis 和 NATS JetStream 的九次集成运行共通过 93 例。覆盖两个快照合同、兼容网关退役方法及 HTTP 路由、聊天及频道成员回归、历史 SQL 行、C04、C09、消息事务、媒体和 RPC 清单。集成用例无失败及跳过。
- 本地双宿主 SDK 的在线位点为 1–2，断线后补齐位点 3–7，PTS 增量为 5。检查回执为 `01a22a64-713d-76f1-b0b1-f02f033e0a17`。
- `cargo check -p mp-server --features im` 和 `cargo check -p mp-server --features im,scylla-backend` 均通过，零编译警告。生产源码的旧计费与匹配关键字检索为空。独立网关正常依赖树排除 `mp-server`。
- 仓储观测和 Diesel 单测共通过 50 项。独立网关套件通过 626 项，另用隔离 Redis 单独通过 1 项并发回归。ScyllaDB 的本轮证据为编译和快照往返合同。
