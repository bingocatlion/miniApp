# F6 控制台 WASM 独立构建

首次生成器测试因没有控制台 WASM 绑定失败。生成器随后按 catalog 输出三套管理面及公开方法。首次实际开发者包中仍能扫描到 `/api/v1/admin` 和 `/api/v1/tenant`。核心管线采用由编译 feature 选定的前缀后，三个包分别只包含自身管理面和 `/api/v1/public`。

真实 Chrome 各加载一套制品，核对 68、83 和 97 个目录方法、两实例的 Bearer 凭据隔离、清除凭据、匿名请求及 ops 的租户头。目录生成与漂移检测通过，三种依赖图均排除 IM，原生默认依赖图排除管理 feature。

构建与扫描已接入 `sdk.yml`，本机用 dev 配置验收。发布体积和 F8 正式 TS 加载由各自任务跟踪。 [复验命令](../detailed-design/sdk/console-sdk.md#9-构建矩阵) [浏览器合同](../../sdk/platforms/web/browser/console-contract.mjs)
