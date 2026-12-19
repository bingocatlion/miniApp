# F8 官网骨架

`web/apps/website` 新增首页、套餐与定价、申请开通、公告、我的授权和 404 六个静态入口，共用 BlankLayout。首页通过导航链接打开四个业务入口，未知路径显示 404 页面。官网可以从 `web/` 独立运行 `pnpm -F website dev` 与 `pnpm -F website build`。 [工作区设计](../detailed-design/frontend/workspace.md#官网骨架)

冻结锁文件安装、工作区 11 个包的类型检查和官网生产构建通过。两个本地 Chrome 场景覆盖开发服务器与生产预览，逐一直接打开六个入口并验证未知路径回退和移动端导航，浏览器无报错。产物只包含 HTML、CSS 和 JavaScript，浏览器没有请求 WASM、公开 API 或外部资源。

F8 任务 1.4 完成，进度 **12/56**，剩余 **44 项**。公开接口和 VitePress 文档在 F8 9.4 接入，业务页面内容由后续阶段交付。
