# F6 4.1 SDK 初始化与宿主模块配置

Rust 宿主可以在 `MpSdkBuilder::modules` 选择本实例开放的模块。已有 `MpConfig` 调用方式继续默认启用当前制品支持的模块。请求制品不支持的模块时，构建在注册实例前返回 9012。复用同一存储根时，模块集与其他实例配置一起参与比较，不一致返回 `AlreadyInitialized`（9021）。相同配置继续返回同一个 `Arc<MpSdk>`。 [Rust 接入示例](../detailed-design/sdk/mp-sdk-core.md#rust-foundation-接入示例)

模块选择与平台授权各自有效。SDK 仍以启动票据确认小程序的权限。实例级模块关闭后，即使票据授予 Store，直接 Store 调用和桥接入口均返回 9012，握手的模块列表省略 Store。原生 IM 关闭时，`AppSession.im()` 在请求 Auth 换取 Wire2 凭据前返回 9012。未被宿主禁用的接口继续按票据校验。 [桥接协议](../detailed-design/sdk/ext-bridge-protocol.md)

Foundation 建立运行时、签名 HTTP 客户端、私有存储根与模块配置。首次应用 Store 操作再打开实际数据库。启动与绑定仍在 Foundation 之后完成。SC-01 在回环监听器上运行，验证五路并发构建只复用一个实例、未绑定账号、无 HTTP 连接且没有创建存储目录。相同根目录的不同模块集返回 9021，关闭后可以按新配置重建。

默认 Rust SDK 全量套件通过 399 项，另有 51 项既有忽略。启用 `im,p2p` 的 SDK 库、Foundation 与签名回环合同通过 954 项，另有 6 项既有忽略。WASM Host 的 IM／IndexedDB 组合通过 `cargo check`，仍有既有的 `js_sys::Object::has_own_property` 弃用提示。SDK 生成事件校验通过，81 个事件及 15 个失败样本无漂移。

原生 IM 组合第一次编译读到了与当前 `api.proto` 不匹配的本地生成产物。以 `cargo clean -p mp-im-protocol --profile dev` 清理该包的可重建制品，再从签入的协议重新生成，原样复跑通过。

```sh
cargo test --locked -p mp-sdk-core
cargo test --locked -p mp-sdk-core --features im,p2p \
  --lib --test platform_foundation --test platform_device_session
cargo check --locked --target wasm32-unknown-unknown -p mp-sdk-wasm \
  --no-default-features --features host,im,client-storage-indexeddb
```
