# F6 7.2 原生启动与更新事件上报

Swift 和 Kotlin 宿主通过 `AppSession.track()` 获取当前应用的持久队列，可以记录启动或更新事件、查询待发数及按需发送一批。事件使用票据绑定的应用和发布版本。发送回执可区分队列为空、等待重试、部分或全部接收。 [绑定文档与调用示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的启动与更新事件)

本机 Auth、分发服务及 Docker PostgreSQL、Redis 合同验证 SDK 重启后重新绑定同一设备和应用，恢复 3 条事件，接收 2 条、丢弃 1 条过期事件，随后队列为空。测试还逐项核对事件 UUID、版本、场景和失败原因。 [实库合同](../../crates/mp-server/tests/support/native_account_track.rs)

原生 FFI 159 项单测、6 项宿主合同通过。Swift 生成代码及调用样例通过类型检查。Android Release 单测 57 项通过，保留 1 项既有跳过，仪器测试 Kotlin 源码编译通过。Updates 单特性编译通过 `wasm32-unknown-unknown`，本地实库套件通过 21 项，保留 5 项既有跳过。 [回归记录](../bugfix/BugFix-20261205-native-track.md)

F6 完成 57/73。7.2 的强类型应用媒体、其余宿主端口及启用 IM 的 Web 构建兼容导出仍待完成。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
