# F6 7.2 原生独立 IM 构造迁移

标准 Swift 和 Kotlin 的独立 IM 由 `MessagingClient.forWire2` 创建。宿主可先注册监听器，再导入自己的 Wire2 授权。文字、群聊和频道方法保留在现有对象上，应用宿主仍通过 `AppSession.im()` 打开授权会话。现有 Swift 和 Kotlin 恢复诊断已迁移。依赖旧 HTTP `AuthManager` 的两个 IM 构造器可通过显式 `legacy-client` 生成。 [绑定设计](../detailed-design/sdk/bindings.md)

| 本机验证 | 结果 |
| --- | --- |
| Rust 原生绑定 | 158 项单测和 5 项宿主合同通过，包括授权导入前拒绝发送，以及切换 Wire2 用户、存储和监听器 |
| Kotlin | Android Release JVM 测试 57 项通过，1 项既有测试跳过 |
| Swift | 恢复诊断和两个测试文件通过类型检查，静态链接本次 Rust 库验证工厂、未授权拒绝和协议配置 |
| ABI 边界 | 标准与兼容 Swift、Kotlin 绑定分别生成并检查构造签名，Android AAR 校验脚本 6 项通过 |

Swift 静态探针使用本地协议夹具完成初始化与授权导入。真实网关消息交付依然由已有的 IM 端到端合同跟踪。标准文件客户端仍公开旧 `AuthManager`，F6 7.2 保持进行中，总进度为 57/73。 [复验记录](../bugfix/BugFix-20261205-native-im-wire2-factory.md) [任务清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
