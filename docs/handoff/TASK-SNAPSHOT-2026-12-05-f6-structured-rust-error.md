# F6 5.1 Rust SDK 错误结构体

平台和 IM 使用同一个 `SdkError` 结构体。目录编号、展示文案、请求 ID、详情及恢复策略随错误一起传递。原有 Rust 导入路径可继续使用，兼容诊断供 IM 恢复分支和旧数字响应使用。新调用方可直接读取 `error.code`，绑定通过 `SdkErrorRecord::from(error)` 接收同一份记录。 [SDK API 设计](../detailed-design/sdk/mp-sdk-core.md#9-错误类型与-error-codesmd-映射)

修改前，回归运行到断言并观察到本地故障和平台拒绝的两个枚举变体。修改后，Rust 检查两种失败的结构体字段，覆盖 35 种旧本地和协议诊断的目录映射，并单独核对服务端拒绝的记录。 [OpenSpec 清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)

Rust 核心与本机集成通过 1,051 项，另有 6 项既有忽略。UniFFI 通过 206 项，真实 C ABI 通过 24 项，Chrome 通过 16 项。Swift 与 Kotlin 分别使用同次原生库调用本机 `prepareLaunch`，读回 1206、请求 ID 和详情。核心全部原生测试目标和服务端 IM 验收目标通过类型检查。

```sh
cargo test --locked -p mp-sdk-core --features im,p2p --lib \
  --test integration_test --test bridge_fixtures --test im_credential_exchange \
  --test platform_device_session --test platform_foundation --test wire2_envelope_sync
cargo test --locked -p mp-sdk-ffi --features p2p,legacy-client --lib --test host_foundation_test
cargo test --locked -p mp-sdk-c-abi-core --no-default-features --features im,p2p-iroh --lib
cargo check --locked -p mp-sdk-core --features im,p2p --tests
cargo check --locked -p mp-server --features im --test im_platform_device_id_postgres_test
```
