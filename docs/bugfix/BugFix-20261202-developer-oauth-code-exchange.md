# 开发者 OAuth 授权码兑换

本机 PG17 中真实签发的开发者授权码提交至 `/oauth2/token`，有效 Basic 认证和 S256 证明被设备表单拒绝，返回 400、业务码 1001。生产路由现按设备凭据或机密客户端表单分别注册，并共用 OAuth 令牌响应和认证后的限流。

机密客户端使用规范 Host 定位租户，核对登记的客户端和认证方式，再按客户端、租户与授权码摘要锁定读取。错误回调保留授权码，已认证客户端的错误 PKCE 消费授权码，重放撤销原授权码关联的访问令牌和刷新族。成功事务同时更新授权码、同意使用时间与分析事件。凭据只存摘要。 [Auth 设计](../detailed-design/services/mp-auth.md)

本机 PostgreSQL 17 与 Redis 验证 13 项 OAuth、4 项路由和 1 项 JWKS 合同。覆盖 Basic 与 POST、缺少认证挑战、未知 issuer、方法与密钥不匹配、精确回调、错误 PKCE、重放撤销和独立 SDK 设备流。F7 OpenSpec 严格校验通过。

本阶段覆盖不含 `openid` 的授权码兑换，以及 `offline_access` 的首代刷新令牌。含 `openid` 的兑换等待 RS256 签发接入，暂不可用时保留授权码。机密客户端刷新、JWT 客户端认证、密钥认证正缓存及真实 Worker 端到端验收由后续阶段跟踪。 [兑换合同](../../crates/mp-server/tests/sdk_authorize_postgres_contract_test.rs)
