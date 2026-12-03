# F3 控制台改密与会话撤销

开发者、租户和运营控制台共用 `auth.password.change` 的 `{old, new}` 请求契约。处理器从签名会话定位账号，沿用已有的六字符注册下限。旧口令和新口令在日志规则中都归为凭据。SDK 和 OpenAPI 从更新后的 API 目录生成。 [API 目录](../detailed-design/api/catalog.md)

PostgreSQL 在一次事务内更新 Argon2id 散列并撤销该账号其他会话。当前会话可继续使用原 access token 和 refresh token。其他会话的访问和刷新立即返回 1102。 [身份服务设计](../detailed-design/services/mp-identity.md)

受限 PG17 HTTP 合同在接线前因 404 失败。接线后验证了旧口令错误返回 1203、撤销写入失败时散列回滚、并发改密只有一个成功、当前会话仍可用以及其他会话和无关账号的独立状态。

本地 Docker PostgreSQL 17 与 Redis 的 18 项控制台及租户隔离合同、284 项 Rust 路由目录合同和 48 项 JavaScript 契约检查全部通过。OpenSpec 严格校验、格式检查、SDK 生成物检查和迁移锁检查通过。发布兼容检查等待 G1 基线。

F3 当前为 **54/78**。2.5 仍需完成账号禁用联动及生产进程装配。 [OpenSpec 任务](../../openspec/changes/f3-identity-base/tasks.md)
