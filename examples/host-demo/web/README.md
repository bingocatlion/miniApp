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

使用已开通 Web 平台的演示宿主和已发布的小程序。在本地 JSON 文件中填写分发服务源地址 `base_url`，以及演示宿主首次签发的 `host_key` 和 `host_key_secret`。命令行的 `--dist-origin` 可覆盖文件中的源地址，也兼容只包含凭据的种子回执。

```sh
node examples/host-demo/web/server.mjs \
  --host-credentials "$demo_host_credentials" --app-id "$published_app_alias" \
  --dimina-dist "$dimina_dist" --mitt-path "$dimina_mitt" --wasm-pkg "$wasm_pkg"
```

演示页、WASM 和分发入口共用回环来源。浏览器在当前页面生成设备签名密钥，用文件中的演示 Host Key 签名。demo 服务把登记、启动检查、清单轮换与清单读取原样交给配置的分发服务。Dimina 根据真实清单提供的 Web 资源地址加载已发布的包。

分发端需要提供已批准的宿主绑定和可用发布。清单中的 Web 资源地址需要允许 demo 来源读取。凭据文件由演示服务读取，浏览器在本机 demo 页面中获取。

同源转发及 mock 回归可运行 `node --test examples/host-demo/{web,mock-dist}/server.test.mjs`。

### 启动、清单轮换与下架验收

在隔离本机 PostgreSQL 数据库 `mp_platform` 上执行迁移，使用 `mp-server seed sample-app --package "$sample_zip"` 发布示例包。示例包的 ZIP 名称与相邻 `config.json` 的应用别名一致。保存首次输出的完整种子回执，并按前面的真实分发配置准备同一份编译产物的本地 CDN。测试会调整本次浏览器登记令牌的到期时间及示例应用的上架状态，测试库应为一次性夹具。

```sh
MP_TEST_BR11_DIST_ORIGIN=http://127.0.0.1:8080 \
MP_TEST_BR11_CDN_ORIGIN="$local_cdn_origin" MP_TEST_BR11_DEMO_PORT=5130 \
MP_TEST_BR11_SEED="$demo_host_credentials" MP_TEST_BR11_PSQL="$(command -v psql)" \
MP_TEST_BR11_PG_SOCKET="$fixture_socket_dir" MP_TEST_BR11_PG_PORT="$fixture_pg_port" \
MP_TEST_WASM_HOST_PKG="$wasm_pkg" MP_TEST_DIMINA_DIST="$dimina_dist" MP_TEST_DIMINA_MITT="$dimina_mitt" \
node --test sdk/platforms/web/browser/manifest-rotation.mjs
```

测试先模拟一次临时轮换失败以取得 SDK 实际使用的旧 URL，再由真实分发服务验证浏览器签名并持久化新令牌。新旧 URL 轮换后分别回读，校验同一发布的版本与包摘要，以及查询参数集合。测试回执只输出状态码和次数。

E-HOST-02 先在线打开应用，随后把示例设为下架，等待分发快照过期。在线拒绝返回 `delisted/keep` 后，断开浏览器的分发请求，再次启动仍返回 9018。两次拒绝都不挂载 Dimina 页面或请求清单。

E-HOST-01 核对真实发布包的 SHA-256，并在 Dimina worker 调用 `MPAuth.__hello`、`MPUpdate.getLaunchInfo`、`MPUpdate.track` 和 `MPUpdate.flush`。事件经同源代理转发签名请求，由本地分发服务写入 PostgreSQL 收件箱和分析 outbox。

## Web 宿主私聊

给真实分发的启动命令加上 `--wire-app-ref "$wire_app_ref"`，并使用启用了 `host,client-storage-indexeddb` 的 WASM 产物。这里的 Wire2 应用引用取自网关配置。Auth 单独部署时，再传入 `--auth-origin http://127.0.0.1:8081`，使用本机实际监听地址。

小程序的启动许可需要包含 `im` 能力和 `im.session` scope，两个宿主账号需要相应授权。给两个账号分别签发短期 `mphu_` 宿主用户令牌。演示页使用本地配置文件中的演示 Host Key。 [签发和双宿主配置](../../../docs/detailed-design/ops/deployment.md#33-双宿主-im-收发与重连验收)

1. 在两个浏览器会话打开演示页。各自启动小程序，再输入对应的宿主用户令牌并连接 IM。
2. 交换页面显示的 IM 用户 ID。各自在「对方 IM 用户 ID」输入另一方的 ID，打开会话并发送消息。
3. 在一端断开 IM，另一端继续发送。点击「重新连接 IM」，界面会补齐该会话的离线消息。

浏览器使用 `AppSession.im()` 与网关建立连接。演示服务仅转发应用会话需要的 Auth 路由，凭据响应带 `Cache-Control: no-store`。 [浏览器合同回执](../../../docs/gates/evidence/f7-local-web-im-demo-3aaa9e42/receipt.json)

本机界面验收使用 `im_platform_device_id_postgres_test` 的 `should_emit_bound_im_readiness_in_a_browser_host`。设置该用例已有的 `TEST_DATABASE_URL` 和 `MP_TEST_WASM_HOST_PKG`，再设置 `MP_TEST_WEB_IM_ASSETS` 指向示例编译产物的 `main` 目录。通过 `MP_TEST_DIMINA_DIST` 和 `MP_TEST_DIMINA_MITT` 提供与启动演示相同的 Dimina 资源。用例启动两个 Web 演示实例，将分发夹具、Auth 和 WSS 都绑定到回环地址。
