# OAuth 同意契约与日志脱敏

生成的 `OauthAuthorizeConsentResponse` 原来要求 `code` 和 `expires_in`。Rust 往返测试对服务设计中的拒绝响应报缺少 `code`。生成的日志字段表也把一次性 `consent_ref` 归为可记录明文的 A 类。

按 ADR-0010 从 API 单源重新生成契约。批准响应提供授权码所含的实际 scope，拒绝只提供状态。生成的日志字段表将 `consent_ref` 归为 D 类。Rust、TypeScript 和 OpenAPI 的契约版本同步更新。 [ADR-0010](../adr/0010-oauth-consent-response.md)

```json
{"status":"denied"}
```

```json
{"status":"code","code":"<authorization-code>","expires_in":60,"granted_scopes":["openid","profile"]}
```

修复前，Node 断言分别复现必填字段与日志分类错误，Rust 复现拒绝响应无法反序列化。修复后，`mp-contract` 290 项测试与 53 项 Node 契约和日志生成测试通过。F7 9.3 仍需服务端开发者授权、同意端点和真实浏览器联调。
