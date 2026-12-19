# F5 离线推送凭据数据库暂时不可用

宿主凭据查询失败时，原路径将数据库连接池超时归类为 `provider_unavailable`，结束该端点的投递。在本机 Docker PostgreSQL 中，`ab_im_app` 先读取已配置的 APNs 版本，再占用凭据连接池的唯一连接。修复前，实库合同返回 `Unavailable("host push credential unavailable: database")`，重试断言失败。

数据库连接、查询和查询任务失败现在返回 `Transient`。首次派发交给现有的持久重试流程，后续尝试继续使用原有退避和端点版本校验。连接池恢复后重新读取当前配置版本。故障期间未调用旧版共享供应商。映射及配置缺失、格式错误和 KMS 解包失败保留原处理。 [详细设计](../detailed-design/services/mp-im.md)

复验使用本机 Docker 和合成凭据。宿主凭据合同通过 15 项，独立 Vault TLS 夹具用例未运行。投递桥合同通过 13 项，其中 4 项使用隔离 Redis 复验跨节点在线视图和重连。`mp-im --features gateway-bin` 全库通过 919 项，另有 1 项隔离 Redis 中继用例通过，其余 4 项保持默认忽略。APNs、FCM 与 Harmony 真机送达及写入到通知的 p95 仍按 8.2 验收。 [OpenSpec 清单](../../openspec/changes/f5-im-p2p-runtime/tasks.md)
