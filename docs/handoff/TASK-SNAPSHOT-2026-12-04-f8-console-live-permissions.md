# F8 11.2 三面控制台权限与退出验收

F8 11.1 的本地 Chrome、Vite、`mp-server`、PostgreSQL 17 和 Redis 继续用于验收。租户通过示例域名的回环 HTTPS 入口访问。登录页、菜单、用户头像退出操作和 API 响应均来自运行中的应用。权限区在授权首页挂载验收控件，直接使用应用安装的 `v-auth` 和 `GatedButton`。 [本地运行步骤](../detailed-design/frontend/consoles.md#133-测试) · [浏览器用例](../../web/e2e/console-live-login.mjs)

| 控制台 | 高权限 | 受限 | 比较的操作 |
| --- | --- | --- | --- |
| 开发者 | DeveloperOwner | DeveloperViewer | 编辑小程序、轮换密钥 |
| 租户 | TenantOwner | TenantAuditor、TenantReviewer | 更新宿主应用、封禁宿主应用 |
| 运营 | PlatformAdmin | PlatformAuditor | 恢复小程序、强制下架 |

开发者控件使用资源所属组织的 `orgRef`，同时校验服务端按钮码和该组织的成员角色。单测覆盖同一账号在不同组织的权限、未知组织、未知角色和服务端缺少按钮码。浏览器回归复现过 Viewer 仍看到编辑按钮，修复后高权限账号显示编辑并启用轮换密钥，Viewer 隐藏编辑并禁用轮换密钥。 [组织权限问题记录](../bugfix/BugFix-20261204-developer-organization-permissions.md)

Web 工作区 167 项单测、工作区类型检查、应用 Lint、权限模板检查和原有三面模拟网关浏览器回归均通过。

最终真实浏览器验收 3/3 通过，耗时约 131 秒。七个账号完成首次登录和退出。四个 MFA 账号从受限会话登记验证器，退出后以密码触发 `1104` 并进入 TOTP 页面，提交新时间步的验证码后取得动态菜单，再次主动退出。11 次主动退出均只发出一条 `auth.logout`，本地密码表单恢复，旧令牌被服务端以 HTTP 401 和 1102 拒绝。

F8 进度为 **41/56**。下一阶段 11.3 验证服务端权限兜底、过期令牌单飞刷新和错误码触发的登出。 [F8 任务](../../openspec/changes/f8-console-foundation/tasks.md)
