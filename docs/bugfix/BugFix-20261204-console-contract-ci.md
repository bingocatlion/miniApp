# 控制台契约 CI 类型与权限检查修复

根工作区的契约类型检查使用独立安装，原配置把前端共用目录下所有 UI 模块作为输入，隔离源码复现 `TS2307`。契约检查现在直接列出 SDK 源码和共用生成文件。生成表单规则使用结构化类型，Web 工作区测试验证它可赋给 Naive UI `FormRules`，并由 Web 工作区类型检查覆盖共用组件。 [根契约类型配置](../../scripts/contract/tsconfig.generated.json) · [表单契约测试](../../web/packages/shared/tests/catalog-forms.test.ts)

SDK 的登录刷新单测在 Node 使用 `Promise.withResolvers`，原类型库缺少相应声明，SDK 类型检查返回 `TS2550`。SDK 测试类型配置加入 `ES2024.Promise`，浏览器发布构建继续以 ES2022 库检查源码。 [SDK 类型配置](../../sdk/console-sdk/tsconfig.json) · [发布配置](../../sdk/console-sdk/tsconfig.build.json)

`product-check` 在控制台 store 夹具中读到 `reports.read` 和 `reports.write`，二者均为虚构权限码。夹具改用两项真实的生成权限码保留原有权限切换断言。越界权限和模板内联字符串探针仍各自触发错误。 [Store 测试](../../web/tests/console/stores.test.ts) · [权限检查入口](../../scripts/dd/product-check.mjs)
