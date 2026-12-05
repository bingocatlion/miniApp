# F6 7.2 平台 SDK 绑定与 Web IM 构建

默认 `@mp/sdk-wasm` 提供 `MpSdk`、`AppSession`、启动、桥接和 IndexedDB。可用 `npm run build -- --im` 加入应用级 `AppSession.im()`、持久发件箱和独立 `MessagingClient.forWire2()`。使用 `SdkClient`、`AuthManager` 或旧文件构造器的客户端可显式构建 `legacy-client`。 [接入示例](../../sdk/bindings-wasm/README.md)

## 本机验收

- 实际生成的标准包 JS 和 TypeScript 声明通过导出检查。分别在干净的消费者目录安装默认包和 IM 包，验证 ESM、CommonJS 及严格 TypeScript。兼容产物确认保留旧构造入口。 [生成产物测试](../../sdk/bindings-wasm/tests/host-surface.mjs)
- 纯宿主与标准原生配置均从过滤后的 UDL 生成 Kotlin 和 Swift。标准产物保留 `MpSdkBuilder`、`AppSession`、`AuthClient`、`StoreClient` 和 `PlatformMediaProcessor`。IM 声明位于独立文件。 [原生接口](../../sdk/bindings-ffi/src/api.udl) [IM 接口](../../sdk/bindings-ffi/src/api_im.udl) [UDL 拆分回执](../gates/evidence/f6-local-im-udl-split/receipt.json)
- 本机 Chrome 通过 6 项生成桥接合同。两位种子用户经真实 Auth、回环 Wire2 WSS 和隔离 Docker PostgreSQL 17 换凭据并分别打开 Dimina 演示。在线双向发送 2 条消息，重连后补齐 5 条。核对连续位置 1–7、跨账号历史拒绝和退出后的推送登记清理。 [浏览器合同](../../sdk/bindings-wasm/tests/im-platform-browser.mjs) [服务端夹具](../../crates/mp-server/tests/im_platform_device_id_postgres_test.rs)
- 安装后的默认 Web 包中，WASM 与 JS 加载器 gzip 合计 642,467 字节，通过 2 MiB 门禁。可选 IM 构建的浏览器包为 2,470,472 字节，完整 feature 增量与原生体积报告继续由 F6 11.1 跟踪。 [体积验收](../detailed-design/migration/sdk-fork-plan.md#6-体积测量)

F6 7.2 已完成，F6 任务进度为 59/73。四端宿主分发和实体设备验收继续在 F6／F7 对应条目跟踪。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
