# PostgreSQL 保持为审计权威写入端

此前 `AUDIT_BACKEND=quickwit` 可能沿用低层配置的禁用状态，也可能使服务启动依赖 Quickwit。文件模式同样把镜像作为主要写入目标。

PostgreSQL 构建默认启用数据库审计。显式选择文件或 Quickwit 时，服务就绪检查仍以 PostgreSQL 为准。兼容日志与同事务入口都按租户写数据库并排入镜像任务，镜像 worker 记录失败并持久化退避。更高优先级的 `APP__AUDIT__ENABLED=false` 仍可显式切换兼容审计服务的启用状态。

PG17 契约用受限服务登录设置 Quickwit 镜像，验证镜像连接失败时，权威审计和业务事务可提交，两个镜像任务仍在队列且失败计数增加。另用隔离 Quickwit 0.8.1 验证恢复时的实际投递格式。
