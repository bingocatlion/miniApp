# 任务快照：f2-server-skeleton 12.1

- 日期：2026-11-04
- OpenSpec change：`f2-server-skeleton`（spec-driven）
- 任务：12.1 `HttpRateLimiter` 标准额度头、429 错误码与 key strategy。
- 进度：67/84；任务 12.1 完成，下一项 12.2。
- 实现：正常和拒绝响应都带 `RateLimit-Limit`、`RateLimit-Remaining`、`RateLimit-Reset`；拒绝响应另带 `Retry-After` 并使用标准错误信封 `code=1005`。公开 `KeyStrategy::{Ip, Tenant, Credential(kind)}`；租户上下文或凭据身份缺失时安全回退到 IP。
- 安全约束：凭据限流只使用不透明、非敏感、稳定标识；禁止把 bearer token 或签名密钥放入后端 key。具体凭据解析留给 12.4。
- 测试：`rate_limit_headers_test` 先因标准额度头不存在失败；实现后通过，覆盖 200 正常响应和 429 的状态、错误码、`Retry-After` 与标准额度头。
- 文档：更新 `docs/detailed-design/services/mp-server.md` 限流链设计与 `docs/detailed-design/services/reliable-processing-dev-notes.md`。
- 后续：12.2 配置公开面 / 授权中心面的 IP 限流阈值 120/60s。
