# F8 控制台按钮权限

三端 `useAccessCodes` 从实时会话读取按钮授予，`v-auth` 隐藏普通动作，`GatedButton` 保留危险动作并在无权限时禁用。`gateReason` 读取权限目录显示所需角色。CS-11 覆盖轮换密钥的角色提示、点击行为和权限更新。 [权限设计](../detailed-design/frontend/consoles.md#52-按钮码-hasauthcode)

112 项前端测试、两项权限 lint 测试、三端类型检查、Lint、依赖边界和生产构建通过。实际 Vite+ CLI 对字面量返回错误。三端均拒绝 `VITE_MP_UI_GATES=N` 的生产构建，运营测试构建以 `N` 通过。 [回归记录](../bugfix/BugFix-20261203-console-permission-gates.md)

本地 Playwright J09 夹具通过真实 `mp-server`、独立 Docker PostgreSQL 和 Redis 复验服务端门禁。测试模式允许点击后，受限会话收到 HTTP 403 与 1103，夹具显示禁止提示。F8 6.4 和 6.5 已完成，累计 24/56 项。
