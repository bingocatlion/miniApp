# F6 5.1 原生 IM 错误记录

Swift 和 Kotlin 宿主可以通过 `AppSession.imWithDetails()` 读取凭据失败的完整记录。该入口与 `im()` 使用相同的已准入会话和执行器。带加密模式参数的独立 IM 构造入口也使用 `PlatformRejected`，携带 `code`、`errorKey`、`displayMessage`、`requestId`、`retryable`、`detailsJson` 和 `retryClass`。 [绑定使用说明](../detailed-design/sdk/bindings.md#swift-私聊实库合同)

UniFFI 0.28 对富错误中直接携带对象有限制。此次通过错误记录字典传输凭据拒绝数据，同时满足通用错误原有的 ABI 约束。原生启动与账号转换也识别结构化平台记录中的数字码。 [问题与回归](../bugfix/BugFix-20261205-native-im-platform-error-details.md)

回环 Auth 返回 `429 slow_down` 后，测试使用实际 UniFFI 编解码器确认 `1005`、`R2`、请求 ID 和 JSON 详情，旧路径在同一测试中只能读回通用错误。回环分发设备登记失败时，原生启动的类型化错误仍携带 `1206`。

启用 IM 的 UniFFI 库与宿主测试通过 161 项，默认宿主测试通过 5 项。Swift 编译器通过新入口和错误模式匹配的类型检查。Kotlin JVM 生成件通过错误记录读写往返，并使用原始 ABI 字节复验标签 17 的 `ApiError501`。

```sh
cargo test --locked -p mp-sdk-ffi --features im --lib --test host_foundation_test
cargo test --locked -p mp-sdk-ffi --test host_foundation_test
```

F6 5.1 继续跟踪 Rust 两个错误模块的合并，以及通用 `SdkError` 和 UniFFI 的统一迁移。 [OpenSpec 清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
