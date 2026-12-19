# F6 7.2 原生应用文件读取

Swift 和 Kotlin 的 `AppSession` 支持查询文件元数据以及下载到宿主指定路径。应用 Bearer 用于签发方请求，独立对象请求使用短期签名链接。SDK 对照元数据检查字节数，写完后原子替换目标文件。 [API 调用示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用文件读取)

回环 HTTP 的四项合同全部通过，覆盖应用凭据隔离、短流与超长流、对象存储二次跳转，以及绑定取消期间保留目标。UniFFI 158 项单测和 5 项宿主合同通过。Swift 类型检查、Android Release Kotlin 编译和 Rust WASM 编译检查通过。 [回归记录](../bugfix/BugFix-20261205-native-open-file-download.md)

本地 Docker PostgreSQL 17 与 Redis 启动实际 `mp-server`。原生绑定完成账号注册、应用授权、直接和队列上传、已发布文件的元数据读取，以及本地签名对象下载后的字节核对。解绑后原句柄拒绝读取。该实库套件 19 项通过，5 项需要额外平台环境的探针沿用原有忽略标记。 [实库合同](../../crates/mp-server/tests/support/native_account_files.rs)

SDK 广泛测试发现 `should_not_affect_other_instance_when_one_shutdown` 在 SDK 自有执行器上执行 shutdown 时返回 `JoinError::Cancelled`。用未修改的基准提交 `ab434453` 按相同功能组合独立构建并复现。

F6 复核后为 56/73。3.1 重新打开，等待修复实例内关闭。7.2 待迁移由旧 `AuthManager` 初始化的文件客户端。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
