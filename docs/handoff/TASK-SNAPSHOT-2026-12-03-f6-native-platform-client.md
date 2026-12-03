# F6 平台原生绑定旧入口迁移

Swift 和 Kotlin 的平台 IM 构建已移除旧的 `SdkClient`、`SdkConfig`、`createClient`。宿主通过 `MpSdkBuilder`、`MpSdk.bindApp()` 和 `AppSession.im()` 使用平台 IM。旧版 Dart、Flutter 原型和上游示例通过 `legacy-client` 获取兼容构建。 [接入说明](../detailed-design/sdk/bindings.md#22-udl_filter-推广)

- Rust 平台 IM 构建通过 158 项库测试和 4 项宿主合同。旧版兼容构建通过 194 项库测试和 4 项宿主合同。纯宿主通过 4 项基座验证。
- Android 本机完成 ARM64 AAR 打包，校验 1,022 个 UniFFI 导出，并确认旧客户端类和原生构造符号均未出现。Gradle 57 项通过、1 项缺少视频夹具跳过。仪器测试 APK 已编译，本轮仅构建该 APK。
- Apple 本机构建 macOS ARM64、iOS ARM64 和双架构模拟器 XCFramework。三个切片均保留 `AppSession.im()` 符号并移除旧构造入口。SwiftPM 35 项通过、4 项按现有测试条件跳过。两端包均采用 dev 原生库验证，管理路径扫描零命中。 [验收回执](../gates/evidence/f6-local-native-platform-client/receipt.json)
- 两个独立 Swift 进程使用新构建的 SDK，经本机 Auth 与 Wire2 WSS 换取设备凭据。隔离 PostgreSQL 17.12 联调核对在线互发两条消息、断线期间的五条消息顺序补齐、历史页一致以及退出后旧会话失效。 [验收回执](../gates/evidence/f6-local-native-platform-client/receipt.json)

F6 仍为 47/73 项。7.2 待补应用级 `AuthClient`、`StoreClient` 强类型绑定，并迁移仍依赖 `AuthManager` 的文件与消息适配。Android 其余 ABI、设备运行和发布级验证在各自任务跟踪。
