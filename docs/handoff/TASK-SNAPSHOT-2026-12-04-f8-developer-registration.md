# F8 5.2 开发者注册与邮箱验证验收

开发者控制台通过生成的 `auth.register` 与 `auth.verify_email` 接入注册表单和邮件验证。注册表单复用 catalog 规则，服务器字段错误和邮箱重复反馈显示在对应输入框。旧 `/verify-email` 链接转入 `/login/verify-email`，验证成功后从地址栏移除令牌。开发者、租户和运营登录仍根据 1104 中的挑战 ID 进入 TOTP 流程。 [页面与路由说明](../detailed-design/frontend/consoles.md#61-developerappsdeveloper)

- 本地 Chrome 模拟服务通过三面原有登录和开发者注册旅程。注册旅程覆盖 1201 邮箱重复与 1001 字段反馈、验证前登录被拒、旧链接兑换、移除 URL 令牌及验证后进入授权首页。首次运行复现缺少注册表单，接线后复现验证模块的 Vue Transition 多根节点错误。 [注册旅程](../../web/e2e/mock-server/developer-registration.mjs) · [过渡修复](../bugfix/BugFix-20261204-developer-verify-email-transition.md)
- Web Vitest **172 项**通过，其中 3 项直接挂载各面的登录组件，验证 1104 切换及原挑战 ID 随 TOTP 提交。全工作区类型检查、开发者 lint、发布构建、生成 API 调用门禁和菜单种子检查通过。 [组件验收](../../web/tests/console/login-challenge.test.ts)

F8 进度为 **53/56**。真实邮件签发、找回密码和未验证账号的服务端访问限制由 MVP1 继续验收。 [F8 任务](../../openspec/changes/f8-console-foundation/tasks.md) · [MVP1 任务](../../openspec/changes/mvp1-web-pages/tasks.md)
