# 原生应用的文件入口

`AppSession` 已提供上传、元数据、下载和队列方法，生成的 Swift 与 Kotlin 缺少设计中的 `file()` 入口。新增的 `AppFileClient` 由当前票据创建，四个异步接口共用原有传输逻辑。入口检查 `file` 能力，各操作继续按票据验证 `file.read` 或 `file.write`。旧 HTTP 兼容构建可同时生成独立的 `FileClient`。 [绑定生成合同](../../sdk/bindings-ffi/tests/host_foundation_test.rs) [Swift 和 Kotlin 示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用文件上传)

本机 PostgreSQL 17、Redis 7、Auth 和签名存储合同通过。直传和队列各发布一条 `miniapp_user` 文件记录。下载回读确认内容和元数据，重新绑定可读取原队列任务。同账号另一应用缺少 `file` 能力时返回 `3004`，关闭票据后已有客户端返回 `1302`。 [实库测试](../../crates/mp-server/tests/support/native_account_files.rs)
