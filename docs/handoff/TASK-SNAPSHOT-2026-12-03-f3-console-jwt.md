# F3 控制台分面 JWT

`JWT_SECRET_DEV`、`JWT_SECRET_TENANT` 和 `JWT_SECRET_OPS` 通过标准配置层独立注入。一旦提供控制台密钥组，加载器校验缺项、长度和重复密钥，错误消息只列配置项名称。 [部署配置](../detailed-design/ops/deployment.md#10-配置与密钥注入)

配置合同 16 项通过。实际服务进程读取 16 字节的运营密钥后，输出 `JWT_SECRET_OPS must contain at least 32 bytes of signing material` 并在监听前以 1 退出。 [问题记录](../bugfix/BugFix-20261203-console-jwt-config.md)

控制台 JWT 具有独立于 IM 传输的声明。验证器按路径所属面选择 HS256 密钥，检查签发方、账号类型、租户边界和有效期，然后请求会话目录核对同一账号、租户、面和会话 ID。 [身份服务设计](../detailed-design/services/mp-identity.md#3-authservice-与按-audience-的-jwt)

本地 Docker PostgreSQL 17.12 回归共 41 项通过，覆盖配置、控制台中间件、租户隔离与限流、OAuth 合同。新增合同使用真实签发的 JWT 和可推进时钟，验证三面的密钥与有效期、开发者令牌访问租户面时的 1102、会话失效后的 1102，以及到期边界的 1101。SDK 生成物和迁移锁一致。详细设计检查仍报告两个既有 C ABI 回调名与目录不匹配。

启用 IM 特性的编译复核使用独立的 `CARGO_TARGET_DIR`，从当前分支重新生成协议后通过。此前共享构建目录中的协议产物包含另一工作树的群聊字段，导致混用时编译失败。

F3 进度为 **48/78**。任务 2.1 已完成，生产控制台仍需接入持久化刷新会话、MFA 和登录入口。任务 1.1 的清单和启动相关配置继续跟踪。 [OpenSpec 任务](../../openspec/changes/f3-identity-base/tasks.md)
