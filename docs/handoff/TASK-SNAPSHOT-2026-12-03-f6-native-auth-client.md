# F6 原生应用 OAuth 授权入口

Swift 和 Kotlin 的 `AppSession.auth()` 已提供票据约束下的 `authorize()` 与静默 `login()`。授权结果通过句柄显式读取一次性 code、PKCE verifier、实际作用域和有效期。纯宿主可独立于 IM 生成此接口。 [接入示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用-oauth)

- UDL 20 项回归通过，纯宿主和 IM/P2P 配置分别通过 81 项和 160 项 Rust 库测试，各有 4 项生成及宿主合同通过。既有核心桥合同 14 项通过，覆盖受信同意的批准和取消。
- Swift 和 Kotlin/JVM 各用两个独立进程，经本机 Auth 和 PostgreSQL 17.12 核对四份授权码的 S256 挑战、实际作用域和账号绑定。票据未批准的作用域返回 3412，退出后的旧授权句柄返回 9010。两端 IM 回归各有两条在线收发及五条断线回补。
- Kotlin/JVM 使用同次构建的静态库在本机重新链接动态库，绕过既有 Mach-O LINKEDIT 对齐故障。Android ARM64 AAR 已核对新增类型和接口及 1,054 个 JNI 导出，Gradle 57 项通过、1 项缺少视频夹具跳过。仪器测试 APK 构建通过，设备运行仍待验收。 [验收回执](../gates/evidence/f6-local-native-auth-client/receipt.json)

F6 仍为 47/73 项。7.2 剩余应用资料及授权列表、撤销的服务端接口与绑定、Store 云同步和旧 `AuthManager` 迁移。
