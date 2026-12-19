# F3 控制台 MFA 访问限制验收

未完成 MFA 的控制台凭据只能访问 MFA、用户资料和登出的目录入口。其他请求在租户和权限处理之前返回 HTTP 403 和业务码 1103。白名单按 HTTP 方法及完整路径匹配。

迁移 `0070` 提供受限身份应用角色调用的 PostgreSQL 函数。它在当前租户内检查运营账号、租户 Owner/Admin 及其角色继承、活跃开发组织的 Owner、租户策略指定的角色和账号登记状态。持有 `mfa=false` 的现有会话在下一次请求时按新的规则处理。 [身份服务设计](../detailed-design/services/mp-identity.md#4-mfa--totp)

本地 Docker PostgreSQL 17.12、控制台路由与权限合同共 18 项通过。迁移从 `8769e4c1` 升级，权限和 RLS 重复应用一致，回滚再升级得到相同的 2697 行结构指纹。启用 IM 特性的独立目录编译通过。

F3 已完成 **52/78**。本阶段验证了实际 JWT、持久会话和中间件。白名单测试使用测试处理器，MFA 登记、5 分钟登录挑战、TOTP 验证及生产接线仍待交付。 [OpenSpec 任务](../../openspec/changes/f3-identity-base/tasks.md)
