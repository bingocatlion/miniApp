# @mp/host-web

`createMiniProgramWebHost` 初始化 WASM 和 dimina 容器。使用返回的 `startMiniProgram(appId, entry?)` 启动，使用 dimina 容器的销毁接口结束视图及其启动票据。 [配置和调用示例](../../../docs/detailed-design/sdk/bindings.md#5-webwasm-bindgen)

## 本地验收

```sh
pnpm --filter @mp/host-web typecheck
pnpm --filter @mp/host-web build
pnpm --filter @mp/host-web test
```

Playwright 的 BR-08、BD-02 Web 测试使用本机 Chrome、`mp-sdk-wasm` 的 `--target web` 宿主构建，以及本地 dimina 的 `@dimina/fe-container-sdk` 构建。在 dimina 的 `fe` 工作区按其 `packageManager` 版本构建 `pnpm --filter @dimina/fe-container-sdk... build`。

```sh
fixture_dir=$(mktemp -d)
npm exec --yes --package=@dimina/compiler@1.3.3 -- dmcc build \
  -c sdk/platforms/web/browser/fixture -s "$fixture_dir"

MP_TEST_WASM_HOST_PKG=/absolute/path/to/wasm-pkg \
MP_TEST_DIMINA_DIST=/absolute/path/to/container-sdk/dist \
MP_TEST_DIMINA_MITT=/absolute/path/to/container-sdk/node_modules/mitt/dist/mitt.mjs \
MP_TEST_DIMINA_APP="$fixture_dir" \
  pnpm --filter @mp/host-web test:browser
```

测试服务用本地分发夹具接收 WASM 的设备登记与启动检查，并将真实编译后的小程序资源交给 dimina worker。
