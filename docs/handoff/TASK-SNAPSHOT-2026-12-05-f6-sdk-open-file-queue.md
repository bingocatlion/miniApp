# F6 2.2 Open API 持久文件队列

`AppSession::open_file_queue` 复用 SDK 文件队列、原始字节分块存储和状态回收。任务持久化 MIME 类型和 Open 上传检查点，分片只使用短时签名链接。授权后的 SDK 实例重开后可按原任务 ID 暂停、恢复、重试或查看回执。 [SDK 设计与示例](../detailed-design/sdk/mp-sdk-core.md)

原生 SQLite 合同在第二片在途时关闭 SDK，建立同一应用的新 SDK 后从数据库找回源字节和检查点，只补传第二片并取得原 `mp_file_` 引用。两个授权句柄共用 50 条未完成任务额度，第 51 条返回 9017。第二个应用独立入队，解绑后旧句柄失效。

无头 Chrome 使用 IndexedDB 验证上传失败后重开 SDK、原任务重试、返回原文件引用，以及清除应用数据后的队列重建。原生和浏览器队列使用本机 HTTP 或 Fetch 夹具。另以本地 Docker PostgreSQL 和对象存储复测实际 Open 预签名、续签和发布路由。 [OpenSpec 清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)

本机 `file` 构建通过 81 项文件测试，10 项已有旧后端现场用例按声明忽略。`file,updates` 构建额外通过两项队列合同和 38 项设备会话测试，Chrome 两项及 Docker Open 路由合同一项通过。F6 2.2 已勾选，变更进度为 54/73。
