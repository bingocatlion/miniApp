# F8 10.2 控制台 WASM 懒加载

开发者、租户和运营控制台在授权菜单初始化完成后，首次发起管理请求时加载各自的 WASM。模块编译与初始化按管理面和产物地址共享，每个 SDK 实例单独持有 Rust 客户端。WASM 加载失败时，`auto` 以 TS 完成原请求并将 `console.sdk.fallback` 上报一次。两种引擎共用令牌刷新和重试策略。 [SDK 设计](../detailed-design/sdk/console-sdk.md#2-初始化与多实例)

- 本地 Playwright 验证三面登录和授权菜单初始化无 WASM 请求，登录后并发管理请求各加载一次，并由 Rust 通过 Vite 代理发送携带 Bearer 和查询参数的请求。开发者面另外覆盖 404 回退、两个独立账号实例共享模块和显式 TS。 [浏览器用例](../../web/e2e/contract-version.mjs)
- 三面独立 WASM 浏览器合同通过。三套生产构建各自只包含对应的 JS 和 WASM 文件，与 SDK 产物逐字节一致。gzip 体积分别为开发者 364,597 字节、租户 329,099 字节和运营 327,317 字节。 [模块合同](../../sdk/platforms/web/browser/console-contract.mjs)
- Console SDK 208 项、Web 166 项单测通过。三面类型检查、OpenSpec 严格验证和生成器一致性检查通过。

F8 进度为 **36/56**。10.3 将在三面复用同一组管线夹具，比较 Chrome WASM 与 Node TS 的请求、响应、异常和重试行为。
