# 控制台 MFA 请求元数据

生成的 Console SDK 为写请求生成 UUID `request_id`。在真实 API 合约测试的 `auth.mfa.enroll` 请求带上该字段后，登记端点返回 HTTP 400 和错误码 1001。挑战验证和绑定确认也使用严格的业务载荷。

MFA 端点在解析业务数据前校验并取出可选的 `request_id`。业务字段仍由各操作单独校验。登记返回二维码配置和一次性展示的恢复码，受限会话验证成功只升级当前访问令牌，密码登录挑战验证则签发完整凭据。

本机 Docker PostgreSQL 17.12、Redis 和真实 API 的七项控制台合约测试通过。用例覆盖 SDK 请求元数据、绑定后菜单、恢复码验证和会话撤销。 [认证设计](../detailed-design/frontend/consoles.md#4-认证-store-改动)
