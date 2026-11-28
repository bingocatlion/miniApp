# Web 小程序宿主演示

演示使用真实 `@dimina/fe-container-sdk`、`@mp/host-web` 与 WASM 宿主。点击「启动小程序」后，浏览器完成设备登记和启动检查，读取清单的 `webBaseUrl` 并加载示例首页。

先按本地分发服务的说明编译示例小程序并生成 zip，再准备 Web 宿主、Dimina 容器和 WASM 的构建产物。 [准备示例资源](../mock-dist/README.md) [SDK 构建说明](../../../sdk/platforms/web/README.md)

```sh
pnpm --filter @mp/host-web build
node examples/host-demo/web/server.mjs \
  --native-package "$demo_build/demo.zip" --web-assets "$demo_build/web" \
  --dimina-dist "$dimina_dist" --mitt-path "$dimina_mitt" --wasm-pkg "$wasm_pkg"
```

在 Chrome 打开命令输出的回环地址，默认端口为 5130。演示进程为本地分发生成临时宿主凭据。点击「关闭小程序」释放容器和本次启动票据。分发场景仍可通过同源 `POST /__demo/state` 切换。

```sh
MP_DEMO_NATIVE_PACKAGE="$demo_build/demo.zip" MP_DEMO_WEB_ASSETS="$demo_build/web" \
MP_TEST_WASM_HOST_PKG="$wasm_pkg" MP_TEST_DIMINA_DIST="$dimina_dist" MP_TEST_DIMINA_MITT="$dimina_mitt" \
pnpm --filter @mp/host-web test:demo
```
