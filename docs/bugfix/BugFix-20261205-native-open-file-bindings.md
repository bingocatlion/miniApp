# 原生应用上传与持久队列

Rust 内核已有 `AppSession::upload_file` 与 `open_file_queue`，Swift 和 Kotlin 只能通过旧文件客户端构造上传入口。生成合同首次运行失败，Swift 缺少 `uploadFile(filename:contentType:data:)`。

原生 `AppSession` 暴露应用账号授权的上传和队列。直接上传沿用内核的授权续期与签名传输。队列操作在同一 SDK 实例执行器上运行，正在提交的任务变更可在外部等待取消后继续完成。任务状态沿用现有的 `FileTransferTask`，当前用户、设备和启动授权仍由内核队列验证。

修复后，原生 FFI 157 项单测和 5 项宿主合同通过。 [应用内调用示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用文件上传)

实库夹具补齐 `file.write` 权限记录的租户可停用字段，并在本地配置签名对象传输。通过实际账号注册、应用授权及分片上传，核对两条独立文件记录与解绑重开后的队列回执。 [阶段快照](../handoff/TASK-SNAPSHOT-2026-12-05-f6-native-open-file-bindings.md)
