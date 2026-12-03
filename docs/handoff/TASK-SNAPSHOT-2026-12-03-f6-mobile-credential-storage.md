# F6 Android 与 iOS 应用刷新凭据存储

F6 4.7 已验收。Swift 和 Kotlin 的宿主构建器均可通过 `setSecureCredentialStore` 接入原生存储。两个演示在原生和映射账号模式下复用这个入口，沿用 Rust SDK 的账号隔离、凭据轮换和退出流程。 [绑定设计与用法](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用凭据存储)

## 验收记录

| 场景 | 结果 |
| --- | --- |
| UniFFI 生成与宿主合同 | 增加生成断言前，旧 Swift 接口缺少 `setSecureCredentialStore` 的红灯已复现。修复后原生宿主合同 4 项通过，覆盖生成、构建后拒绝替换存储，以及退出和关闭的不同生命周期 |
| Rust 应用 OAuth | 设备、账号与应用授权合同 35 项通过，包含 SC-03 的十路并发 1101 单次刷新，以及从受保护存储恢复后先移除旧令牌再兑换 |
| Android | SDK AAR、测试 APK 及宿主演示 Kotlin 编译通过。API 34 ARM64 模拟器使用系统 Android Keystore 验证写入缓冲区擦除、重开读取、替换、命名空间隔离和幂等删除 |
| Swift UniFFI | iOS 目标使用真实生成的 Swift 接口检查演示构建配置。macOS Swift 加载本次编译的 Rust 动态库，核对构建时无回调、退出按设备命名空间删除一次、普通关闭保留 |
| iOS Keychain | ARM64 模拟器的隔离 Xcode App 使用真实 Security 框架。验证空值、原始字节读写、重开、覆盖、隔离和幂等删除。直接运行缺少模拟器访问组的探针曾返回存储错误，设置模拟器专用签名配置后通过 |

本轮把移动端系统存储和 UniFFI 回调分别验证。移动端完整宿主制品与真实 Auth 下的重启续期组合验收、实体设备验收仍需在 F6 发行任务和 F7 13.1 执行。 [F6 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)

## 复验

```sh
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0
cargo test --offline --locked -p mp-sdk-ffi --no-default-features \
  --features host,rustls-tls --test host_foundation_test
cargo test --offline --locked -p mp-sdk-core --no-default-features \
  --features im,updates,request,rustls-tls --test platform_device_session
openspec validate f6-sdk-core-and-bindings --strict
```

在 Android API 34 测试设备运行 `KeystoreSecureStorageTest#hostCredentialRecordReopensAndIsDeletedByNamespace`。iOS 模拟器目标使用 Xcode 构建，读取项目指定的 `SimulatedKeychain.entitlements`。正式设备包由实际应用签名定义默认的访问组。 [Android 测试入口](../../sdk/platforms/android/src/androidTest/kotlin/co/mp/sdk/KeystoreSecureStorageTest.kt) [iOS 工程配置](../../examples/host-demo/ios/project.yml)
