# F8 3.4 控制台 SDK TypeScript 体积门禁验收

`frontend` 工作流在 SDK 构建后，从 `package.json` 的 ESM `exports` 逐项打包，计入传递依赖并限制每个入口的 gzip 体积为 60,000 字节。门禁退出前写入 JSON 与作业摘要，超限的作业也会上传报告。 [工作流](../../.github/workflows/frontend.yml) · [检查脚本](../../sdk/console-sdk/check-size.mjs)

本地 Node 22.23.5 Linux Docker 运行与 CI 相同的检查脚本。当前两个发布入口 `.` 与 `./fallback` 的 gzip 体积分别为 **14,688** 和 **6,559** 字节。F8 3.1 跟踪的分面及 Vue 导出写入包清单后会自动进入门禁。 [体积 JSON](F8-3.4-console-ts-budget.json)

3 项脚本验收覆盖预算内通过、入口引用的文件致使超限退出 1 且保留报告，以及入口引用的构建文件缺失。首次运行触发显式未实现错误。实现后 Node 22 本地容器与 macOS 均通过。SDK 常规构建、现有发布入口导入和 213 项 Vitest 用例通过。 [脚本测试](../../sdk/console-sdk/tests/verify-size.mjs)

F8 进度为 **51/56**。 [任务清单](../../openspec/changes/f8-console-foundation/tasks.md)
