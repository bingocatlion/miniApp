# 退役 IM 匹配和助手入口

F5 任务 1.4 要求移除上游匹配和助手能力。兼容网关原先仍注册七个匹配 RPC 和两个助手 RPC，并挂载七条 `/matchmaking` HTTP 路由。PostgreSQL 仓储使用 Diesel 占位定义，ADR-0007 的迁移集没有创建对应表。

## 实现

- 兼容与独立网关共用退役 Wire2 方法表。调用七个匹配 RPC（500–506）、`bots.sendCustomRequest` 或 `bots.getBotCommands` 时，在认证前即返回状态 12 `METHOD_NOT_SUPPORTED`。既有 27 个退役账号编号沿用同一策略。
- 删除 HTTP 路由、助手、匹配服务、各后端仓储和无目标表的两项停用测试。旧匹配 HTTP 路径返回 404。Diesel 生成器和现有 schema 的占位定义均已移除。
- 历史 Scylla JSON 快照中的退役字段作为不透明数据随原快照读写，避免正常会话状态更新覆盖这些字段。

## 验证

- RED 阶段在迁移后的 PG17 上运行兼容网关注册表和 Wire2 测试，断言失败并输出 `{"method_id":500,"wire_name":"matchmaking.create"} is still registered`。
- GREEN 阶段检查兼容入口的 36 个退役 RPC 均无一元和流处理器，PENDING_AUTH 回包均为 `METHOD_NOT_SUPPORTED`，三个身份仓储的行数一致。七个旧 HTTP 入口均返回 404。快照保留四个历史字段。
- 独立网关回环 TCP 合同分别建立已认证、待认证连接，验证正常加密 RPC 和匹配、助手的退役错误。
- 在临时 PostgreSQL 17.12 应用 `core,im` 共 91 个迁移后执行 Diesel 生成器，生成结果排除两张占位表。提交仅取此次生成器变更对应的删除差异。RPC 清单及 manifest 重生成无漂移。
- 独立 crate 常规套件通过 625 项，原来标为 `ignored` 的并发 Redis 合同用独立 Redis 显式运行通过。兼容网关在 PG17、Redis 和 NATS 的五个测试目标共通过 41 项，包括网关就绪、私聊收发和差量、RPC 清单及 LIKE 转义。
- `cargo check -p mp-server --features im,scylla-backend` 通过。该组合仍报告原有的 P2P 证书未使用重导出告警。本阶段的 Scylla 验证覆盖编译和 JSON 快照契约。
