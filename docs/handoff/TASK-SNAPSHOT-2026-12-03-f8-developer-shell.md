# F8 开发者控制台骨架

基于固定的 Soybean Admin v2.3.0 源码建立 `web/apps/developer`。应用声明独立的 `dev` 面、本地与生产 API 地址、登出码、存储前缀以及 Vite 环境类型。从 `web/` 运行 `pnpm -F developer dev` 可打开本地登录页。工作流的控制台构建从 `web` 工作区安装并执行类型检查。 [工作区设计](../detailed-design/frontend/workspace.md)

冻结锁文件安装、八个包的类型检查与生产构建已通过。开发服务器和生产预览均通过本地桌面登录、移动端从首页跳转登录和 404 验收。空表单在本地拦截，匿名路由和登录页图标从应用包加载。生产预览通过文档 iframe 的来源及沙箱检查。 [启动回归](../bugfix/BugFix-20261203-developer-shell-bootstrap.md)

F8 任务 1.2 完成，进度 **10/56**，剩余 **46 项**。租户与运营控制台、平台登录 SDK、MFA 和动态菜单继续由后续任务跟踪。
