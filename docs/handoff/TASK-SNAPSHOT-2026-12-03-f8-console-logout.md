# F8 三端会话退出

开发者、租户和运营控制台的主动退出接入生成的 `auth.logout`。退出先请求撤销当前服务端会话，再清理浏览器中的访问令牌、刷新令牌和有效期。SDK 可刷新当前会话中的过期令牌后重试撤销。退出请求与本地清理都检查会话是否已更换。 [认证设计](../detailed-design/frontend/consoles.md#4-认证-store-改动)

前端工作区 79 项、SDK 207 项测试通过。三个 Vite 进程均将请求转发到本机测试服务上的正确面端点。独立 Docker PostgreSQL 17.12 与 Redis 上的 `console_runtime_mounts_login_refresh_mfa_and_revokes_bearer` 通过，分别验证了三端后端退出。 [回归记录](../bugfix/BugFix-20261203-console-logout.md)

F8 5.4 已完成，F8 共完成 17/56 项。正式登录、MFA 页面及动态菜单联调由 F8 4.3、5.1–5.3 和 6.2 跟踪。
