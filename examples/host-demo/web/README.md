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

## 接入真实分发

使用已开通 Web 平台的演示宿主和已发布的小程序。把演示宿主首次签发的 `host_key`、`host_key_secret` 保存在本地凭据文件中。以下命令连接本机运行的分发服务。

```sh
node examples/host-demo/web/server.mjs \
  --dist-origin http://127.0.0.1:8080 \
  --host-credentials "$demo_host_credentials" --app-id "$published_app_alias" \
  --dimina-dist "$dimina_dist" --mitt-path "$dimina_mitt" --wasm-pkg "$wasm_pkg"
```

演示页、WASM 和分发入口共用回环来源。浏览器在当前页面生成设备签名密钥，用文件中的演示 Host Key 签名。demo 服务把登记、启动检查、清单轮换与清单读取原样交给配置的分发服务。Dimina 根据真实清单提供的 Web 资源地址加载已发布的包。

分发端需要提供已批准的宿主绑定和可用发布。清单中的 Web 资源地址需要允许 demo 来源读取。凭据文件由演示服务读取，浏览器在本机 demo 页面中获取。

同源转发及 mock 回归可运行 `node --test examples/host-demo/{web,mock-dist}/server.test.mjs`。
