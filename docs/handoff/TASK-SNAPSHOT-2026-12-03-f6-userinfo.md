# F6 应用 UserInfo 资料读取

`GET /oauth2/userinfo` 已接入 Auth。签发域决定租户，只有该租户的有效用户 Bearer 可以读取当前小程序的 OpenID 和生效作用域内的字段。手机号或邮箱披露与审计在同一租户事务内提交，审计保存字段名。接口返回 `Cache-Control: no-store`。 [服务端设计](../detailed-design/services/mp-auth.md#14-userinfo-与开放-api-鉴权)

Rust 内核与 Swift、Kotlin 的 `AuthClient.getUserInfo` 复用 SDK 内部令牌。空作用域请求只读取 OpenID，令牌过期返回 1101 时最多换令牌重试一次。宿主显式读取原生句柄中的字段。 [接入示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用-oauth)

- PostgreSQL 17.12 合同 13 项通过，覆盖跨租户拒绝、字段投影、脱敏审计、审计失败时拒绝披露、过期和撤销。
- SDK 会话合同 37 项通过，覆盖 1101 换令牌、Bearer 请求和忽略未请求资料。WASM 目标编译通过。宿主及宿主加 IM/P2P 两种 FFI 组合分别通过 85 项和 164 项测试。
- Swift 和 Kotlin/JVM 均通过本机双宿主 Auth、WSS 与隔离 PostgreSQL 合同。两个生成绑定均用真实签发的令牌读取小程序 OpenID，空作用域未返回昵称、手机或邮箱。测试服务把回环请求映射到夹具签发域，Kotlin/JVM 使用同版 Rust 静态库重链接的 macOS 动态库。
- Android ARM64 AAR 核对 1,072 个 UniFFI 导出，Gradle 单测 57 项通过、1 项跳过，仪器测试 APK 构建成功。设备运行仍待验收。 [验收回执](../gates/evidence/f6-local-userinfo/receipt.json)

F6 仍为 47/73 项。7.2 剩余授权列表与撤销、Store 云同步以及旧 `AuthManager` 调用迁移。
