# 文件回收进程夹具缺少身份应用角色

本机 PostgreSQL 夹具用受限登录启动 `MP_ROLE=worker`。真实进程会在登记后台任务前初始化 Casbin。读取待初始化租户的只读事务通过 `SET LOCAL ROLE mp_identity_app` 访问目录函数，旧夹具登录因此收到 `permission denied to set role "mp_identity_app"`。

为夹具登录补齐启动所需的身份应用角色。登录仍使用 PostgreSQL 的角色授权和 RLS，回收动作继续通过文件 worker 的租约和角色执行。回归保留真实二进制启动、HTTP 就绪和实际回收的断言。
