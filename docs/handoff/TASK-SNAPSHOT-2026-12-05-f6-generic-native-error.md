# F6 5.1 通用原生 SDK 错误接口

Swift 和 Kotlin 的通用 SDK 错误现可读取完整的 `PlatformRequestFailure`。SDK 保留原有错误分类并统一传输七个字段。旧版的字符串载荷改为结构化记录，原生库和新生成的绑定须成套发布。 [绑定示例](../detailed-design/sdk/bindings.md)

修复前的真实 UniFFI 编码回归无法找到请求 ID。修复后，Rust 编码和解码均保留平台记录，Swift 和 Kotlin 调用本机设备登记并读回 1206 及相同详情，Kotlin 通过 3 项错误绑定测试。 [问题记录](../bugfix/BugFix-20261205-sdk-generic-native-error.md)

启用 P2P 与兼容客户端的 UniFFI 配置通过 206 项。默认宿主配置通过 90 项。服务端 IM 验收目标通过 `cargo check`，Swift 的两个绑定测试文件通过 Xcode 工具链类型检查。

```sh
cargo test --locked -p mp-sdk-ffi --features p2p,legacy-client --lib --test host_foundation_test
cargo test --locked -p mp-sdk-ffi --lib --test host_foundation_test
cargo check --locked -p mp-server --features im --test im_platform_device_id_postgres_test
```

F6 5.1 后续需要将 Rust 核心变体折叠到统一的 `SdkError` 结构体。 [OpenSpec 清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
