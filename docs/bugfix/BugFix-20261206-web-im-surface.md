# Web 标准宿主的 IM 导出

对 `host,client-storage-indexeddb` 实际生成的 JS 运行导出测试，旧构建返回 `standard Web host exports SdkClient`。默认 WASM 现在包含平台宿主，启用 IM 后提供 `AppSession.im()` 和独立 `MessagingClient.forWire2()`。历史 `SdkClient`、HTTP 认证、文件及直接存储接口由显式 `legacy-client` 构建保留。 [生成产物测试](../../sdk/bindings-wasm/tests/host-surface.mjs)

npm 入口曾将手写声明应用于所有产物。标准包现在按 Web、Node.js、Bundler 和无模块目标分别指向同次生成的声明。独立安装包后检查了 ESM、CommonJS 和 TypeScript 导入。自定义 `lib` 的严格 TypeScript 工程可包含 `DOM` 与 `ESNext.Disposable`。 [构建和兼容入口](../../sdk/bindings-wasm/README.md)

浏览器的跨账号历史合同原先比较内部状态码 4000。应用门面返回公共错误记录，回归现在核对 `1001` 和 `error.params.invalid`，并在拒绝后继续验证同账号权限内的历史和同步。 [错误词典](../detailed-design/_conventions/error-codes.md)

演示的静态资源清单同步加入宿主 SDK 依赖的 `consent.js` 与 `nativeAccount.js`。缺少这两个文件时，Chrome 在加载宿主入口时收到 404，应用无法启动。 [演示静态路由](../../examples/host-demo/web/server.mjs)

macOS 的 `mktemp` 会把位于扩展名前的占位符当作文件名处理。残留探针文件可导致 clang 探测误报。探针现在直接编译标准输入，支持多个并发构建。可选 IM 构建采用面向体积的 Rust 配置，保留 wasm-bindgen 和 Binaryen 所需的 WASM 特性段。 [发布构建脚本](../../sdk/scripts/build-wasm.sh) [工具链探针](../../sdk/scripts/setup-wasm-toolchain.sh)
