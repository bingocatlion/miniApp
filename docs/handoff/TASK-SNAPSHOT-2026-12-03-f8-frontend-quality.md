# F8 前端质量门禁

`frontend.yml` 从 Git 跟踪的应用目录生成构建矩阵。冻结安装、依赖边界、TypeScript、Lint 和 Vitest 检查通过后，矩阵中的应用才开始构建。CI 保存 JSON 和 LCOV 覆盖率报告。根工作区执行契约类型检查与现有 Console SDK 测试。 [工作区设计](../detailed-design/frontend/workspace.md#前端质量门禁)

macOS 和本地 Node 22 Linux 容器均通过冻结安装、依赖边界、类型检查、Lint 与四个应用的生产构建。Vitest 在开发者、租户、运营和官网项目共运行 46 项测试。三个控制台分别达到 store **82.46%**、组合函数 **73.89%** 的行覆盖率。官网的路由用例通过，官网当前没有 store 或组合函数目录。Console SDK 207 项测试通过。

最小 Vitest 用例虽然通过，但因 store 仅 0%、组合函数仅 2.21%，整体进程被 70% 行覆盖率门禁拒绝。隔离应用探针在冻结安装后触发 `TS2322`，Lint 探针触发语法错误。空 `web/apps` 时，工作流的发现命令输出空矩阵，根检查在空目录的隔离检出中通过。`actionlint` 校验通过。

F1 2.8 已完成本地验收。GitHub API 返回 `frontend.yml` 的 `disabled_manually` 状态，F8 1.6 保持待 PR 验收。F8 清单为 **13/56**，路由清单任务 1.7 可独立推进。
