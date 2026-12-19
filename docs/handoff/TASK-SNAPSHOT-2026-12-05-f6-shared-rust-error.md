# F6 5.1 共用 Rust SDK 错误类型

平台 SDK、IM 协议和存储共用 `error::SdkError`。`errors::SdkError` 重导出同一类型，调用者可以直接传播错误。其中连接失败、RPC 超时和数据库错误分别归入 SDK 字典的 9001、9002 和 9020。服务端返回的错误继续携带完整 `SdkErrorRecord`。 [SDK 错误设计](../detailed-design/sdk/mp-sdk-core.md#9-错误类型与-error-codesmd-映射)

旧 IM JSON 和 WASM 错误对象保留 5000、8000、8400 和 9050。对于这四个重合变体，Rust 的 `error_code()` 采用平台编号，旧 IM 数字诊断可通过 `legacy_im_error_code()` 读取。共用的 `network()` 和 `auth()` 构造函数返回 `NetworkError` 和 `AuthenticationError`。旧协议变体仍可显式构造。

回归测试在合并前运行至断言失败，提示 `expected one Rust SDK error type`。同一用例检查合并后 IM 连接失败的类型、9001 和重试属性。另有序列化回归核对四个旧 IM 编号。宿主入口保持原有 IM 失败分类，其中网关不匹配会在建立连接前返回配置错误。

Rust 核心及选定的本机集成通过 991 项，另有 6 项既有忽略。UniFFI 通过 169 项，真实 C ABI 通过 24 项，无头 Chrome 通过 16 项。WASM 复测使用仓库工具链设置脚本和本机 ChromeDriver。

```sh
cargo test --locked -p mp-sdk-core --features im,p2p --lib \
  --test integration_test --test bridge_fixtures --test im_credential_exchange \
  --test platform_device_session --test platform_foundation
cargo test --locked -p mp-sdk-ffi --features p2p --lib --test host_foundation_test
cargo test --locked -p mp-sdk-c-abi-core --no-default-features --features im,p2p-iroh --lib
cargo test --locked --target wasm32-unknown-unknown -p mp-sdk-wasm --no-default-features \
  --features host,im,client-storage-indexeddb --test host_bridge_test --test error_handling_unit_test
```

F6 5.1 仍开放。后续需要将 Rust 内部变体折叠到统一结构体，并在 Swift、Kotlin 核对通用 UniFFI `[Error] interface SdkError` 的字段。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
