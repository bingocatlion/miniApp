# F6 5.1 跨绑定 SDK 错误记录

Rust 的平台错误和 IM 协议错误可转换成同一个 `SdkErrorRecord`。已有的 `PlatformError` 是此结构的兼容名称。C ABI 通过回调携带整份记录。WASM Host 返回同样的结构，旧 Web API 的 `Error` 对象也保留平台响应字段。 [SDK 设计](../detailed-design/sdk/mp-sdk-core.md#9-错误类型与-error-codesmd-映射)

C ABI 审批拒绝回归在修改前得到 `error.general`，旧 WASM `Error` 对象的对应字段为空。回归验证 `3902` 的错误键、服务端请求 ID、JSON 详情和 R4 均可读回。Chrome 签名设备登记合同使用注入的 HTTP 拒绝验证 `1206` 整份记录经 JS 传递。 [问题记录](../bugfix/BugFix-20261205-sdk-error-record-boundaries.md)

Rust 核心和三组本机集成通过 980 项，另有 6 项既有忽略。真实 C ABI 的 IM、Iroh 配置通过 24 项，模拟内核和 C ABI 合同通过 51 项。Chrome 的 WASM Host 和旧 `Error` 对象测试共通过 16 项。

```sh
cargo test --locked -p mp-sdk-core --features im,p2p --lib \
  --test bridge_fixtures --test im_credential_exchange --test platform_device_session
cargo test --locked -p mp-sdk-c-abi-core --no-default-features --features im,p2p-iroh --lib
cargo test --locked -p mp-sdk-c-abi-core --lib --test c_abi
```

通用 Rust `SdkError` 的两个兼容枚举以及通用 UniFFI 抛错类型继续由 F6 5.1 跟踪。 [OpenSpec 清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
