# F6 原生 SDK 主动撤销应用授权

Rust 通过 `AppSession::revoke_authorization(id)` 调用 R1。Swift 和 Kotlin 通过 `AuthClient.revokeAuthorization(id)` 调用，授权 ID 来自当前应用的 `getAuthorizations()`。SDK 使用内部 Bearer 请求 `DELETE /v1/open/authorizations/{id}?view=app`，保留平台错误码以及绑定和票据的生命周期检查。 [接入示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用-oauth)

撤销在同一应用的签发与续期之后执行。服务器确认撤销后，SDK 清除该应用所有作用域的内存令牌和持久化刷新令牌。安全存储删除失败时返回错误，下一次申请应用令牌会先重试清理。原应用票据可继续用于重新授权。同一账号的其他应用凭据独立保留。

## 本机验收

新增合同先以 9012 复现 SDK 缺少撤销实现，UDL 独立合同先确认生成接口缺少该方法。复验覆盖服务器拒绝时保留凭据、并发刷新结果也被清理、安全存储不能删除时拒绝发送旧令牌、恢复后重新授权，以及其他应用的访问凭据和刷新记录保持有效。

SDK 会话合同 40 项及 UDL 过滤合同 23 项通过。Swift 与 Kotlin/JVM 从同次原生库构建生成接口，各加载两个本机宿主，经真实 Auth、Wire2 与隔离 PostgreSQL 17.12 验证列表 ID 可用于撤销，数据库提交一条 R1 完成记录。两端原有的双向 IM、断线补齐和退出合同也通过。`wasm32-unknown-unknown` 宿主内核编译通过。全量详细设计校验仍报告原有两个 C ABI 回调名未进入 API 目录。

## 剩余工作

F6 仍为 **48/73**。7.2 继续跟踪 Store 云同步与旧 `AuthManager` 调用迁移。宿主跨应用撤销、租户端撤销及已建立 Wire2 会话的撤销传播另行验收。
