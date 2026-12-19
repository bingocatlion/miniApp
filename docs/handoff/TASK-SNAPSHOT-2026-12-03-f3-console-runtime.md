# F3 控制台认证运行时验收

正式 `mp-server` 为开发者、租户和运营三面注册登录、刷新和登录 MFA 验证。三面签名密钥独立，签发和验证共用 PostgreSQL 会话目录。Redis 保存撤销标记与待确认 MFA 登记，KMS 保护 TOTP 密钥。验证码网关通过独立的 HTTPS 端点及服务凭据配置，本地测试使用回环网关。 [运行与配置](../detailed-design/services/mp-identity.md)

本地 Docker PostgreSQL 17 和 Redis 配合真实 API 二进制验证了五次失败后的验证码判定、刷新轮换、跨面拒绝和登出后两类旧令牌失效。运营账号从受限会话完成 TOTP 登记后，通过登录挑战提交恢复码并取得新会话。此前的改密、账号禁用、撤销缓存回退、登录策略和配置合同也通过，共 33 项检查。 [问题记录](../bugfix/BugFix-20261203-console-runtime-auth.md)

默认构建和无默认特性构建通过。无默认特性验收发现通用的 Argon2id 辅助模块被错误地限定为 PostgreSQL 构建，已移除该编译限制，使旧认证路径可继续编译。

F3 2.5 已完成，进度 **55/78**。控制台审计仍由 2.9 跟踪。 [OpenSpec 任务](../../openspec/changes/f3-identity-base/tasks.md)
