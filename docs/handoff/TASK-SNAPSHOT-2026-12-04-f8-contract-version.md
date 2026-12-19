# F8 9.3 控制台契约版本提示

## 交付

开发者、租户、运营控制台在入口 HTML 写入共用的 `contract_release_id`，并在页面挂载后匿名读取同源 `GET /api/v1/version`。掌握有效的版本差异后显示中文、英文或日文横幅。版本检查期间、接口不可用或响应不符合版本格式时，用户可以继续登录并使用控制台。

发布构建沿用 Git 提交前 12 位与 API catalog 哈希生成版本。发布任务可以将同一个 `MP_CONTRACT_RELEASE_ID` 传给服务端和前端。本地开发与服务端共用 `dev-<contract_hash>`。Vite 将版本路径转发到配置的网关。生产控制台通过同源代理读取同一个后端。 [构建与接入说明](../detailed-design/frontend/consoles.md#131-构建)

## 验收

- 三端本地 Playwright 验证版本一致和不一致的显示行为。开发者端额外验证 HTTP 503、畸形版本和在版本请求返回前登录。应用到本地 HTTP 夹具之间经过实际 Vite 代理。 [浏览器用例](../../web/e2e/contract-version.mjs)
- 三端生产构建的 HTML 版本与发布脚本输出一致。开发者生产产物通过本地同源代理读取隔离 PostgreSQL 环境中运行的真实 `mp-server` 版本，同时显示横幅和登录表单。
- 前端 166 项测试、版本生成脚本 2 项测试、三端类型检查、Lint 和依赖边界通过。

本地复测命令为 `node web/e2e/contract-version.mjs`。运行需要安装根工作区和 Web 工作区依赖，并提供本机 Chrome。

下一阶段 F8 9.4 接入官网公开目录与文档站产物。
