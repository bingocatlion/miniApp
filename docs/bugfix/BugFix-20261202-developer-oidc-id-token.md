# 开发者 OIDC 身份令牌

本机 `openid` 授权码已签发，兑换返回 503 和平台码 1003。`0059` 记录已校验设备会话的建立时间，并在刷新族保留原始认证时间。

授权码与刷新签发 RS256 `id_token`。签名使用 issuer 公布的当前公钥做一致性校验，成功后再核对授权码或刷新族、客户端及当前密钥。密钥不匹配或签名失败时保留现有凭据。配对 OpenID 按小程序持久化，UnionID 和资料声明按 scope 提供。手机号和邮箱不进入令牌。 [Auth 服务设计](../detailed-design/services/mp-auth.md)

本机 21 项 OAuth、路由和 JWKS 合同通过。开发 RSA PEM 签名使用实际 JWKS 验证，覆盖公钥错配保留授权码，以及恢复公钥后的成功兑换。无 Redis 构建复验同一 OIDC 合同通过。Vault 适配通过 3 项本机合同，核对 SHA-256、PKCS#1 v1.5 与固定密钥版本，未连接实际 Vault 集群。 [Vault Transit 签名接口](https://developer.hashicorp.com/vault/api-docs/secret/transit#sign-data)

核心迁移使用上一提交作基线，已通过升级、回滚和重新应用的模式指纹校验。发布前应用迁移 `0059`，同时更新 `db/roles.sql` 以授予 Auth 读取同租户小程序组织 ID 的列级权限。 [迁移](../../db/migrations/core/2026-12-02-000059_0059_oidc_authentication_time/up.sql)
