# F8 控制台共享包与依赖检查

`@mp/console-sdk-adapter` 通过 `link:../../../sdk/console-sdk` 引用现有 SDK，`@mp/web-shared` 导出生成权限码，`@mp/web-locales` 提供共享词条的包入口。SDK 构建和 207 项测试通过，Vite 通过适配包的相对链接成功打包 `SDK_VERSION`。工作区 14 个包的类型检查通过。 [工作区设计](../detailed-design/frontend/workspace.md#共享包与依赖方向)

四个应用及共享包的依赖检查已纳入前端构建前置作业。使用 CI 相同的 `pnpm --dir web check:dependencies` 在本地隔离检出验证，正常源码通过。在租户应用加入开发者登录组件的导入后，检查报告 `no-cross-app-import` 并以状态码 1 退出。回归测试另覆盖 Vue 动态导入、TypeScript 类型与路径别名、包名导入和共享包反向引用。故障样例在本地运行。

F8 任务 1.5 完成，进度 **13/56**，剩余 **43 项**。请求适配逻辑、词条和完整前端门禁由各自的后续任务实现。
