# @mp/host-web

`createMiniProgramWebHost` 初始化 WASM 和 dimina 容器。使用返回的 `startMiniProgram(appId, entry?)` 启动，使用 dimina 容器的销毁接口结束视图及其启动票据。 [配置和调用示例](../../../docs/detailed-design/sdk/bindings.md#5-webwasm-bindgen)

映射账号宿主可配置 `ports.hostUserTokenProvider`，从宿主的登录缓存读取当前令牌。收到 `requestRefresh('rejected')` 后，宿主异步刷新登录缓存并向已绑定的 SDK 提交 `sdk.updateHostUserToken(newToken)`。同账号续期后原应用会话可继续使用。 [宿主端口示例](../../../docs/detailed-design/sdk/bindings.md#web-映射账号)

原生账号宿主设置 `nativeAccount: true`，用 `createNativeAppBinder(sdk)` 在受信宿主界面按需完成登录和应用绑定。自有界面可以调用 `sdk.requestNativeOtp`、`sdk.registerNativeAccount` 和 `sdk.loginNativeAccount`。 [Web 原生账号示例](../../../docs/detailed-design/sdk/bindings.md#web-原生账号)

## 本地验收

```sh
pnpm --filter @mp/host-web typecheck
pnpm --filter @mp/host-web build
pnpm --filter @mp/host-web test
```

Playwright 的 BR-08、BD-02 Web 测试使用本机 Chrome、`mp-sdk-wasm` 的 `--target web` 宿主构建，以及本地 dimina 的 `@dimina/fe-container-sdk` 构建。在 dimina 的 `fe` 工作区按其 `packageManager` 版本构建 `pnpm --filter @dimina/fe-container-sdk... build`。

```sh
pnpm --filter @mp/miniapp-sdk build
pnpm --filter @mp/host-web build
fixture_dir=$(mktemp -d)
npm exec --yes --package=@dimina/compiler@1.3.3 -- dmcc build \
  -c sdk/platforms/web/browser/fixture -s "$fixture_dir"

MP_TEST_WASM_HOST_PKG=/absolute/path/to/wasm-pkg \
MP_TEST_DIMINA_DIST=/absolute/path/to/container-sdk/dist \
MP_TEST_DIMINA_MITT=/absolute/path/to/container-sdk/node_modules/mitt/dist/mitt.mjs \
MP_TEST_DIMINA_APP="$fixture_dir" \
  pnpm --filter @mp/host-web test:browser
```

测试服务用本地分发和 Auth 夹具处理设备登记、启动检查和 Ed25519 设备会话证明。Chrome 运行真实编译后的小程序并执行 81 个桥事件的路由样本。已注册的模块通过 dimina worker 测试，其余模块的入口错误由浏览器中的 WASM 宿主验证。就绪流通过 worker 验证 `watch`、`onEvent`、`unwatch` 和票据结束事件。

原生账号合同随 `test:browser` 运行。已有 Web 宿主构建与 `MP_TEST_WASM_HOST_PKG` 时，可以从仓库根目录执行 `node --test sdk/platforms/web/browser/native-account-contract.mjs`。单独运行此合同只需 WASM 产物和已构建的 `@mp/host-web`。

真实原生账号合同使用上述 Web host 和 WASM 制品，在浏览器通过受信宿主弹窗操作发码、注册、登录及应用绑定。运行 `scripts/migrate/test-env.sh run -- cargo test --offline --locked -p mp-server --no-default-features --features miniapp-sdk-oauth,miniapp-distribution,redis-cache --test manifest_token_repository_postgres_contract_test should_complete_live_native_account_in_the_web_host -- --ignored --nocapture`。可以用 `MP_TEST_BROWSER=webkit` 和本机 `MP_TEST_WEBKIT_EXECUTABLE` 切换引擎。合同经本地 `mp-server`、Docker PostgreSQL 17、Redis 和回环邮件接收端验证。 [联调记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-web-native-login-ui.md)

worker 还验证 `MPUpdate.track` 持久入队和 `MPUpdate.flush` 的已确认条数。夹具核对真实 WASM 请求的宿主签名、票据绑定版本和平台字段。

`MPAuth` 在绑定前和绑定后都通过 worker 验证初始 `auth_changed` 和重复取消。原生签名合约还覆盖 OAuth 兑换后的 scope 签发、过期、跨票据隔离和 3414 撤销。

宿主默认在顶层文档展示 `MPAuth.authorize` 的同意提示。自定义宿主可在设备 ports 中传入 `showConsent(prompt, signal)`，用取消信号结束提示。提示不接收设备凭据、授权码或 PKCE verifier。

配置上方 `MP_TEST_*` 浏览器产物路径后，可从仓库根目录运行 `cargo test -p mp-server --no-default-features --features miniapp-sdk-oauth,miniapp-distribution,redis-cache --test sdk_authorize_postgres_contract_test should_complete_developer_authorization_through_the_real_web_worker -- --ignored --test-threads=1`。该合同还需要本机 Docker 的 `TEST_DATABASE_URL` 与 `MP_TEST_REDIS_URL`，并在临时回环端口运行实际 Auth 路由。验收内容包含拒绝 9003、无效 scope 3412、批准、开发者 S256 兑换以及数据库授权行。

独立 IM 工作流通过 `bash sdk/scripts/prepare-web-auth-test.sh <目录>` 生成宿主 WASM、Dimina v1.8.0 容器制品和编译后的小程序。该脚本需要已安装的工作区依赖、与 Cargo.lock 同版的 `wasm-bindgen`、WASM Rust 目标、LLVM 以及 Node.js 22.22.3 或更新版本。工作流使用 `MP_TEST_BROWSER=chromium` 启动工作区 Playwright 安装的无头浏览器。本机默认使用已安装的 Chrome。

测试使用 `openssl` 为临时回环 HTTPS 服务签发测试证书。通过 worker 发起的 `MPRequest.request` 兑换 `openid` 授权，服务端核对 Bearer 并返回响应。另一个未列入许可清单的端口返回 3416。测试还核对授权快照后的 scope 更新。

用 `--no-default-features --features host,mp-sdk-core/file` 构建第二个 WASM 产物。将 `MP_TEST_WASM_HOST_PKG` 指向该包，并以 `MP_TEST_BRIDGE_FILE=1` 跑同一命令。该构建验证未授权文件操作返回 3004、合法自定义前缀通过路径校验，以及绝对路径、遍历路径和跨应用路径返回 1103。

BR-10 额外使用以 `--no-default-features --features host,im,client-storage-indexeddb` 构建并经 `wasm-bindgen --target web` 打包的 WASM。将 `MP_TEST_WASM_IM_PKG` 指向该目录，使用同一个 `test:browser` 命令。用例通过真实 Auth HTTP 请求校验令牌对和设备签名，再核对 dimina worker 收到 3801 流内通知。溢出用例把 256 次拒绝积压到逻辑订阅，验证 worker 对该订阅仅发送一次 9015、同模块的另一订阅仍可收包，取消后可重新订阅。

设置 `MP_TEST_BRIDGE_PERF=1` 后，测试服务将测量页设为跨源隔离。每个桥事件预热 32 次后采集 1,000 个处理器主线程样本。测试默认使用本机 Chrome。设置 `MP_TEST_BROWSER=webkit` 可使用已安装的 Playwright WebKit，必要时用 `MP_TEST_WEBKIT_EXECUTABLE` 指向现有可执行文件。 [性能回执](../../../perf/baseline/sdk-bridge-br06.md)
