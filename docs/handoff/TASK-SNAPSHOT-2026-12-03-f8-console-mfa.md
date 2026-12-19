# F8 控制台双重验证

三个控制台增加 `/login/totp` 与 `/login/mfa-enroll`。现有验证器用户可以提交动态验证码或恢复码。首次登记在页面本地渲染二维码及恢复码，确认后保留刷新令牌、换用已升级的访问令牌并重新加载菜单。MFA 端点校验并接收 SDK 携带的请求 ID。 [认证设计](../detailed-design/frontend/consoles.md#4-认证-store-改动)

本地 Playwright 模拟 API 验证了三个控制台的首次登记和 TOTP 登录，并验证开发者端的恢复码登录。94 项前端工作区测试、三端类型检查与生产构建通过。本机 Docker PostgreSQL 17.12 与 Redis 上的七项真实 API 合约测试全部通过。 [后端回归](../bugfix/BugFix-20261203-console-mfa-request-metadata.md)

运营控制台另通过真实 `mp-server` 与独立 Docker 数据库完成浏览器验证。首次登录展示二维码及十枚恢复码，输入验证器验证码后加载授权菜单。新浏览器会话收到 1104，以恢复码完成登录并再次加载菜单。

F8 5.3 完成，累计 21/56 项。F8 5.2 中的 TOTP 子模块已交付，开发者自助注册和邮箱验证仍由相应任务跟踪。
