# F6 7.2 原生本地媒体与文件认证解耦

标准 Swift 和 Kotlin 绑定新增 `FileManager.openLocal`。宿主可以在自己的目录中导入文件和处理本地媒体。在线文件通过绑定应用的 `AppSession` 授权和传输。旧 `AuthManager`、`FileClient` 和相应构造器由显式 `legacy-client` 构建提供。 [绑定设计与示例](../detailed-design/sdk/bindings.md#原生本地媒体缓存)

标准 UniFFI 159 项单测和 6 项宿主合同通过，兼容构建 193 项单测和 6 项宿主合同通过，纯宿主构建 6 项合同通过。覆盖标准 UDL 生成、本地缓存重开后回读原文件、远程操作拒绝和兼容入口保留。 [红灯与回归记录](../bugfix/BugFix-20261205-native-local-file-manager.md)

Swift 宿主加载本地 Rust 静态库，导入文件并校验缓存目录与源文件字节。Android Release 单测 57 项通过，1 项沿用既有忽略。标准仪器测试 Kotlin 编译通过，发布门禁 6 项单测通过。本地 Docker PG17 和 Redis 下的原生账号及分发套件 19 项通过，5 项额外平台探针沿用既有忽略。 [实库合同](../../crates/mp-server/tests/support/native_account_files.rs)

F6 仍为 57/73。7.2 继续核对详细设计中的应用子门面和端口，以及启用 IM 的 Web 构建兼容导出。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
