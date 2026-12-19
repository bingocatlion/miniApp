# F6 2.2 按文件引用完成上传

`UploadSessionService::complete_file_by_ref` 接收 Open API 的 `mp_file_…` 文件引用。仓储在带 RLS 的租户事务内按租户、应用、用途和文件 UUID 查找上传会话。查找与行锁共用事务，带用户的调用还需匹配会话所有者。使用会话 UUID 的入口与新入口共用分片核验、合并、计量和完成回执。 [服务端详细设计 §14.1](../detailed-design/services/mp-server.md)

新增部分索引 `mp_file.ix_upload_session_file_ref`。索引保留已有会话数据，可逆迁移 `0097` 支持从前一版本升级。数据库中出现歧义映射时，服务按 1002 拒绝请求。

回归用例通过真实的本地签名 PUT 路由写入分片。实现前命中 `resolve user upload by Open file reference` 的未实现桩。用例核对跨租户、跨应用和跨用户拒绝，将会话 UUID 当作文件 UUID 时拒绝，合法引用可完成，重放只读原回执且配额只增加一次。

本机 PostgreSQL 17 和 MinIO 通过 40 项存储、仓储、上传会话及回收契约测试。回收进程夹具为受限登录补齐 Casbin 初始化所需角色后，真实进程的启动、HTTP 就绪和过期会话回收通过。迁移从上一提交升级，执行回滚和重装后，2757 行 schema 指纹一致。 [夹具修复记录](../bugfix/BugFix-20261205-upload-reaper-fixture-role.md)

服务端阶段还需接入 OAuth 文件权限和配额政策，把完成回调接到持久文件记录、租户存储计量与 webhook，并将两个路由挂到 Open 面。之后运行 SDK、真实 HTTP 路由、PostgreSQL 和对象存储的联调，接入非 IM 持久上传队列。 [OpenSpec 清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
