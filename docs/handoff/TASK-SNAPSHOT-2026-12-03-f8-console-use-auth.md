# F8 三端共享认证流程

`@mp/console-sdk-adapter/vue` 提供共享 `useAuth`，三端 Pinia store 负责接入各自 API、语言、存储和路由。应用能通过 `useAuth` 登录、验证 MFA、退出和刷新资料。资料刷新更新角色、按钮权限和语言，同一会话合并并发刷新。退出时只撤销目标会话。 [认证设计](../detailed-design/frontend/consoles.md#4-认证-store-改动)

103 项工作区测试、三端类型检查、Lint、依赖边界和生产构建通过。共享认证代码继续纳入覆盖率门禁。运营控制台已用本机真实 API 和独立 Docker PostgreSQL、Redis 重跑首次绑定和恢复码再次登录。 [会话隔离回归](../bugfix/BugFix-20261203-console-auth-session-isolation.md)

F8 5.5 已完成，F8 累计 22/56 项。
