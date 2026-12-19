# F6 7.2 原生应用文件接口

Swift 与 Kotlin 通过 `AppSession.file()` 获取 `AppFileClient`。入口检查当前应用启动票据的 `file` 能力。上传、元数据、下载和持久队列继续使用当前票据的读写授权。 [接口与示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用文件上传) [问题记录](../bugfix/BugFix-20261206-app-file-client.md)

本机 PostgreSQL 17、Redis 7、Auth 和签名存储的两项合同通过。实测直传、队列发布、下载回读和重新绑定后读取原任务。未获文件能力的应用返回 `3004`，已关票据及其文件客户端返回 `1302`。 [实库合同](../../crates/mp-server/tests/support/native_account_files.rs)

无 IM 与标准 FFI 构建分别通过 93 和 166 项测试。Swift 文件调用示例通过类型检查，Android 的 Kotlin Release 示例编译通过。两种标准绑定均排除旧集成客户端，显式兼容构建可同时生成 `AppFileClient` 与 `FileClient`。原生媒体端口的 UDL 签名通过对照检查。F6 当前 58/73，7.2 继续跟踪宿主配置与端口契约。 [绑定生成合同](../../sdk/bindings-ffi/tests/host_foundation_test.rs) [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
