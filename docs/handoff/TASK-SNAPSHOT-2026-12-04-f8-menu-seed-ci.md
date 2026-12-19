# F8 6.3 控制台菜单种子门禁验收

GitHub Actions 的 `frontend` 工作流在 `dependency-boundaries` 作业执行 `node scripts/check-menu-seed.mjs`。该命令从三个应用的 Elegant Router 生成路由与菜单交接清单计算期望种子，并与实际由服务端读取的三份种子比较。工作流将校验设为后续构建的依赖。 [CI 工作流](../../.github/workflows/frontend.yml) · [门禁脚本](../../scripts/check-menu-seed.mjs)

在本地运行 CI 的同一命令，开发者、租户、运营的现有种子全部通过。在隔离的文件副本中分别移除一个服务端种子 key 后，三个用例均以退出码 1 失败，并逐一报告缺失的 `orgs`、`reviews` 和 `approvals`。源工作树的种子文件继续参与真实登录和菜单验收。 [F3 播种验收](TASK-SNAPSHOT-2026-12-03-f3-console-demo-seed.md)

F8 进度为 **45/56**。本次记录来自本地门禁复验，F8 1.7 和 F3 3.6 的 PR 交接记录由各自的任务跟踪。 [F8 任务清单](../../openspec/changes/f8-console-foundation/tasks.md) · [F3 任务清单](../../openspec/changes/f3-identity-base/tasks.md)
