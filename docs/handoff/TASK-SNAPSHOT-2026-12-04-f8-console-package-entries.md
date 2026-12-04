# F8 3.1 控制台 SDK 发布入口验收

`@mp/console-sdk` 提供根入口及 `./dev`、`./tenant`、`./ops`、`./fallback`、`./vue`。分面入口各自打包本面的生成方法，与根入口共用实例注册表。租户的 `sdk.management.tenant.reviews.decide` 使用同一份生成方法和请求管线。Vue 组合函数由 SDK 提供，控制台适配器接入应用的会话存储、菜单映射、权限说明和退出效果。 [使用说明](../detailed-design/sdk/console-sdk.md#6-vue-composables)

- `pnpm -F @mp/console-sdk build`、生成物一致性检查和 213 项 SDK Vitest 用例通过。4 项发布入口验收覆盖六个包入口、分面 bundle、租户调用和独立 Vue 宿主的菜单，NodeNext 验证了外部消费者的类型声明。首次运行分别复现缺少子路径及生成声明缺少扩展名。 [运行验收](../../sdk/console-sdk/tests/verify-exports.mjs) · [声明修复](../bugfix/BugFix-20261204-console-sdk-esm-exports.md)
- 从干净构建打包并解压到其他目录后，本地 Node 22 Docker 验证五个非 Vue 入口独立导入，加入宿主 Vue 后验证 `./vue`。六个入口中 gzip 最大为根入口的 15,272 字节，低于 60,000 字节。 [六入口体积报告](F8-3.1-console-entry-budgets.json)
- Web 工作区类型检查、lint 和 169 项 Vitest 用例通过。迁移的 SDK Vue 源码覆盖 273/304 行，保持 70% 的行覆盖率门禁。单独的 Web 工作区构建可解析自己的 Vue 依赖。三面 Chrome 均通过模拟服务完成登录与菜单加载，运营面也通过本地真实 F3 登录、权限和退出回归。 [覆盖率配置](../../web/vitest.config.ts) · [Chrome 用例](../../web/e2e/mock-server/browser.mjs) · [真实 F3 用例](../../web/e2e/console-live-login.mjs)

F8 进度为 **52/56**。 [任务清单](../../openspec/changes/f8-console-foundation/tasks.md)
