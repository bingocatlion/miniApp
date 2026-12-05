# F6 7.2 原生应用文件上传

Swift 与 Kotlin 可通过 `AppSession.uploadFile` 上传文件，也可通过 `AppSession.openFileQueue` 提交、查询、暂停、恢复、重试、取消和删除任务。两个入口复用内核的应用 OAuth、签名对象传输和持久化分片检查点。队列任务完成后返回服务端的文件引用。 [原生调用说明](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用文件上传) [内核队列设计](../detailed-design/sdk/mp-sdk-core.md#open-api-文件上传)

生成合同先复现 Swift 缺少应用上传方法。修复后，原生 FFI 157 项单测和 5 项宿主合同通过。Swift 应用示例类型检查和 Android Kotlin Release 离线编译通过。 [复验记录](../bugfix/BugFix-20261205-native-open-file-bindings.md)

本地 Docker 共通过 20 项清单、账号和 Open 文件实库合同。新增用例经真实账号注册、分发票据、`file.write` 同意、签名 PUT 和完成请求，验证直接上传与队列上传各发布一条小程序用户文件记录。解绑后旧队列句柄失效，重新绑定后以原任务 ID 读到上传回执。5 项既有跨语言宿主用例保持忽略。 [实库用例](../../crates/mp-server/tests/support/native_account_files.rs)

本阶段提供旧文件上传调用的迁移入口。现有示例和兼容探针中的旧文件及 IM 客户端仍需迁移，F6 7.2 继续跟踪。 [任务清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
