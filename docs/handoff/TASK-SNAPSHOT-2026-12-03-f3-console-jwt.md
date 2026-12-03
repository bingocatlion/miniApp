# F3 控制台分面 JWT

`JWT_SECRET_DEV`、`JWT_SECRET_TENANT` 和 `JWT_SECRET_OPS` 通过标准配置层独立注入。一旦提供控制台密钥组，加载器校验缺项、长度和重复密钥，错误消息只列配置项名称。 [部署配置](../detailed-design/ops/deployment.md#10-配置与密钥注入)

配置合同 16 项通过。实际服务进程读取 16 字节的运营密钥后，输出 `JWT_SECRET_OPS must contain at least 32 bytes of signing material` 并在监听前以 1 退出。 [问题记录](../bugfix/BugFix-20261203-console-jwt-config.md)

F3 目前为 **47/78**。本阶段完成了任务 1.1 的控制台密钥检查，清单和启动相关配置继续跟踪。任务 2.1 的签发和鉴权测试正在推进。 [OpenSpec 任务](../../openspec/changes/f3-identity-base/tasks.md)
