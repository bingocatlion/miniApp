# F8 控制台 pnpm 工作区

以 Soybean Admin v2.3.0 的固定提交 `d2dfefd757e37d8d6077ea1cea6181fb628d6097` 布置 `web/` 工作区，迁入七个 `@sa/*` 包和 MIT 授权。补齐 Vue、VueUse、UnoCSS 及 `@sa/*` 的包级依赖。根工作区负责 SDK 与独立 Web IM，控制台使用单独的锁文件。 [工作区设计](../detailed-design/frontend/workspace.md)

首次验收确认 `web/pnpm-workspace.yaml` 缺失。实施后使用 pnpm 12.10.1 和 Node 26.7.0 在空目录按冻结锁文件安装，七包全部通过类型检查。根工作区以 pnpm 10.22.0 重新安装并验证三项 SDK 类型检查和契约生成物。已核对两个工作区的包发现范围。

F8 任务 1.1 完成，进度 **9/56**，剩余 **47 项**。下一阶段建立开发者控制台骨架，三控制台路由清单仍由 1.7 跟踪。
