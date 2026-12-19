# F7 宿主桥订阅验收

F7 5.6 完成。文件、媒体和原生 P2P 使用同一票据隔离、取消和结束模型。每个模块的物理订阅独立，多个逻辑订阅可以共用同一回调。账号解绑、票据关闭或过期结束对应的订阅。 [协议细节](../detailed-design/sdk/ext-bridge-protocol.md#5-订阅模型r29)

- 本地签名 Rust 合同在旧代码复现 `MPFile.watch` 返回 9012。修复后 18 项桥合同通过，分别核对取消隔离、重复取消、关闭时的 `end`、旧回调失效和未交付上传业务的 9012。
- Rust 单元测试 905 项通过，6 项保留既有的单独运行标记。随机 `watch/unwatch` 守恒、进度合并、256 条上限、9015 和 IM 3801 回归通过。小程序 JS 壳 27 项测试通过。
- Chrome 加载新构建的 WASM 和 Dimina v1.8.0，5 项本机浏览器合同通过。81 个桥事件中，51 个经 Dimina worker，30 个经浏览器 WASM 宿主。文件和媒体各收到一个终止包，Web 的 P2P 门控继续生效。

本轮交付订阅控制、路由和生命周期。文件传输、媒体任务、P2P 消息及小程序 IM 会话数据的生产者按各业务变更跟踪。Android、iOS 和 Harmony 的完整设备矩阵由 F7 13.1 跟踪。 [F7 任务](../../openspec/changes/f7-host-integration-harmony/tasks.md)

## 复验

```sh
cargo test --offline --locked -p mp-sdk-core --no-default-features \
  --features media,p2p,updates,request,store,rustls-tls --lib --test bridge_fixtures
node sdk/tests/bridge-fixtures/validate.mjs
node --test sdk/tests/bridge-fixtures/validate.test.mjs
node sdk/tests/bridge-fixtures/gen.mjs --check
openspec validate f7-host-integration-harmony --strict
```

浏览器复验用 `host,js,single-threaded,mp-sdk-core/media,mp-sdk-core/store` 构建 `mp-sdk-wasm`，导出 Web 制品后运行 `pnpm --filter @mp/host-web test:browser`。 [浏览器配置](../../sdk/platforms/web/README.md)
