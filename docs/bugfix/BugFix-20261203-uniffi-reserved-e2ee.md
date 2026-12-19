# 原生绑定过滤预留的 E2EE 操作

`real_udl_without_e2ee_has_no_e2ee_api` 在改动前以退出码 101 失败，并报告 `regular UDL exposes e2ee_init_private_runtime`。普通 UniFFI 构建公开了预留的密钥、私有加解密运行时、会话映射与密文文件方法。

相关 UDL 声明使用 `@feature(e2ee)`。构建 `mp-sdk-ffi/e2ee` 会触发 Rust SDK 的 D15 预留错误。`ImClient.fromPlatformWithEncryption` 仍允许调用方表达加密模式，选择 E2EE 在设备签名和网络请求前返回 9012。旧版只读能力快照和更新诊断保留。Swift 和 Kotlin 的原生差异验收工具在预留 E2EE 模式下也直接返回 9012。

BD-01 分别验证 `im`、`im-group`、`p2p`、`animation` 和 `e2ee` 缺席时的生成接口，并检查 128 种组合的管理面排除。旧 Dart C ABI 兼容策略仍按 F6 7.5 跟踪。

- 过滤测试 23 项通过。启用 `host,im-group,p2p,animation,rustls-tls` 的原生 FFI 通过 163 项单测和 4 项宿主集成测试。旧客户端兼容配置通过 Cargo 检查。
- Swift 绑定从本机 macOS ARM64 库的 UDL 生成并链接该库。SwiftPM 36 项通过、4 项跳过。通过生成的 `ImClient` 实际调用，确认 9012 在签名回调前返回。
- Android ARM64 使用 NDK 27.2 构建发布 AAR，Kotlin 与 Swift 使用逐字节一致的 UDL。Gradle 单测 57 项通过、1 项跳过。仪器测试 APK 构建完成。AAR 的 JNI 和 macOS 静态库符号均无预留操作，保留加密模式选择入口。Android 设备运行由设备矩阵跟踪。
