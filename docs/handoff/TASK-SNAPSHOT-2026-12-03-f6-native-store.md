# F6 原生应用 Store 阶段快照

Swift 和 Kotlin 平台宿主新增 `AppSession.store()`，提供本地二进制键值的读取、写入、删除和 TTL。它复用 Rust 应用 Store，每次操作按原票据和绑定校验权限。纯宿主可独立于 IM 使用。 [接入示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用本地-store)

- UDL 回归由缺失 `StoreClient store()` 转为 19 项通过。纯宿主 Rust 80 项库测试及 4 项绑定合同通过。
- 34 项设备会话合同通过，覆盖跨应用和 SDK 实例的数据隔离、未批准 Store、保留数据解绑与清除数据解绑。
- 两个生成 Swift 绑定的独立进程经本机 Auth、PostgreSQL 17.12 和 Wire2 WSS 核对读写二进制值、TTL、删除与退出失效。私聊在线互发两条，重连后补齐五条。 [验收回执](../gates/evidence/f6-local-native-store/receipt.json)
- Android ARM64 AAR 含 `StoreClient` 类和四个新增入口，1,032 个 JNI 导出通过校验。Gradle 57 项通过、1 项因缺少视频夹具跳过。验证使用 dev 原生库，未运行 Android 真机。
- 严格 Clippy 在构建脚本的两处既有多余借用报错，仍需清理后复跑。

F6 仍为 47/73 项。7.2 剩余 Store 分页查询、批量清理和云同步，应用级 `AuthClient`，以及现有 `AuthManager` 调用迁移。
