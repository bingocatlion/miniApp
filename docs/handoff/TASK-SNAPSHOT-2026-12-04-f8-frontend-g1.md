# F8 1.8 四应用 G1 验收

2026-12-04 在 `web/` 执行 `pnpm -r --filter './apps/*' build`，开发者、租户、运营、官网四个发布构建均成功。Chrome 从各自独立的本地预览入口加载生成的 `dist`，四项启动检查全部通过，无页面脚本异常。截图视口为 1280 × 900。 [构建日志](f8-g1/build.txt) · [浏览器结果](f8-g1/browser.txt)

| 应用 | 启动证据 |
| --- | --- |
| 开发者 | `/login` 响应 HTTP 200，显示 MP Developer 和可编辑的密码表单。[截图](f8-g1/developer.png) |
| 租户 | `/login` 经回环 HTTPS 打开，从实际本地 API 加载 Console demo 品牌并显示中文密码表单。[截图](f8-g1/tenant.png) |
| 运营 | `/login` 响应 HTTP 200，显示 MP Ops 和可编辑的密码表单。[截图](f8-g1/operations.png) |
| 官网 | 公开首页响应 HTTP 200，点击 Documentation 后打开 `/docs/` 并以 HTTP 200 加载 VitePress 脚本。[截图](f8-g1/website.png) |

复验脚本执行真实发布构建，控制台使用夹具 API 的契约版本。浏览器通过本地桥接取得租户品牌，其余请求限制在回环环境。脚本自动回收本次预览、浏览器和 Docker 夹具。G1 完成后 F8 进度为 **47/56**。 [复验脚本](../../web/e2e/frontend-release-smoke.mjs) · [任务清单](../../openspec/changes/f8-console-foundation/tasks.md)
