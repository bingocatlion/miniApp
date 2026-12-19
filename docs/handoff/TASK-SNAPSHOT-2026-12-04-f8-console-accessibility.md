# F8 11.5 控制台无障碍验收

2026-12-04，本地 Chrome 158 与 Axe 对三面控制台的编译产物完成 12 次整页扫描。每面覆盖登录页和真实登录后的首页，视口为 1280 × 900 和 768 × 900，均达到零 serious、零 critical。 [Axe JSON 报告](F8-11.5-console-accessibility.json)

| 控制台 | 实际界面语言 | 登录页扫描 | 首页扫描 | Serious / Critical |
| --- | --- | --- | --- | --- |
| 开发者 | `en-US` | 2 | 2 | 0 / 0 |
| 租户 | `zh-CN` | 2 | 2 | 0 / 0 |
| 运营 | `en-US` | 2 | 2 | 0 / 0 |

浏览器运行于减少动态效果的系统偏好，连接本机真实 `mp-server`、PostgreSQL 17 和 Redis。开发者使用 Viewer，租户使用 Auditor，运营账号通过真实 MFA 登记进入首页。报告保留每次扫描的通过规则数和命中选择器。六次首页扫描各有一条 moderate `region` 发现，零 serious / critical 门禁通过。 [运行步骤](../detailed-design/frontend/consoles.md#133-测试) · [浏览器脚本](../../web/e2e/console-live-accessibility.mjs)

修复了无名称的图标按钮、NProgress 的无效 ARIA 角色，以及登录和布局小标题的颜色对比。桌面首页在登录提示淡入完成后扫描，提示仍可见。前端类型检查、四应用 lint 及 167 项 Vitest 测试通过。 [修复记录](../bugfix/BugFix-20261204-console-accessibility.md)

F8 进度为 **43/56**。本次报告覆盖 11.5 的登录与首页。全路由扫描和 11.4 的 SDK 真实业务矩阵另由各自的验收项跟踪。 [任务清单](../../openspec/changes/f8-console-foundation/tasks.md)
