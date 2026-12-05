# 原生应用会话的启动事件上报

Swift 和 Kotlin 原生宿主缺少启动和更新事件的强类型入口。生成合同复现了 `Swift missing func track() throws`。`AppSession.track()` 接通现有持久队列及发送租约，桥接和原生入口共享事件归一化。SDK 从票据取应用和版本，失败原因经枚举边界规整，批量参数无效时整批拒绝。 [调用示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的启动与更新事件)

Updates 独立编译曾因 `ModuleSet::require` 受其他模块的 Cargo 特性限制而失败。该方法由 Updates 特性提供，使最小构建也能校验宿主是否启用了该能力。

本机 Docker 合同通过实际注册和签名启动建立原生会话。首次 SDK 关闭后旧句柄返回 9010，同设备重开后复用已认证身份并为应用取得新票据。回读 3 条待发事件，签名提交后服务端确认接收 2 条及丢弃 1 条过期事件。测试查询 PostgreSQL 核对事件 UUID、应用、发布版本、场景和筛选后的原因，并验证再次刷新得到 `Empty`。 [实库合同](../../crates/mp-server/tests/support/native_account_track.rs)
