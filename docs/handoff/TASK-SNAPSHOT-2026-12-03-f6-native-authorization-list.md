# F6 原生应用授权列表

已绑定应用通过 Rust `AppSession::get_authorizations()` 或 Swift、Kotlin 的 `AuthClient.getAuthorizations()` 读取当前小程序的有效授权。原生结果提供授权 ID、作用域、授予时间和可选的最近使用时间。SDK 从受信 Auth issuer 读取 `view=app`，在请求前后核对当前绑定和票据，拒绝其他小程序的记录或账号视图分页。UserInfo 与授权列表复用原生和浏览器各自的受信 Bearer 传输，收到 1101 时换令牌重试一次。 [接入示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用-oauth)

SDK 会话合同 38 项通过，覆盖应用视图、SDK Bearer、拒绝外来应用记录和拒绝意外游标。Swift 和 Kotlin/JVM 使用从匹配原生库生成的绑定，经本机 Auth、Wire2 和隔离 PostgreSQL 17.12 验证两个宿主账号各读取一条当前小程序的 `im.session` 授权。Swift 使用匹配的 macOS 原生静态库。Kotlin/JVM 在本机重链接同版静态库供 JNA 加载。回环夹具将两条资料读取路由的请求 Host 映射到已登记签发域。

## 原生成品扫描

Android AAR 的首次扫描发现 `/api/v1/dev`。授权列表原先通过 `Surface::prefix()` 查找前缀，二进制因而包含该函数其他分支中的管理面字符串。路径改为固定开放面前缀加目录定义的相对路径，应用请求仍为 `GET /v1/open/authorizations?view=app`。

重建后的 Android ARM64 发布 AAR 通过管理面扫描，包含 `Authorization` 类及 `get_authorizations` JNI 导出。Gradle 单测 57 项通过、1 项因视频夹具缺失跳过，仪器测试 APK 构建完成。该 AAR 的 Rust 部分使用 dev 构建，设备运行尚未验收。

F6 仍为 **48/73**。7.2 的 R1 主动撤销、Store 云同步与旧 `AuthManager` 迁移继续跟踪。
