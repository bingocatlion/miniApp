# 分发合同 API 的启动角色

真实签名清单、别名启动检查和原生账号链路的 API 进程在 Casbin 引导阶段退出。夹具登录角色能够读身份数据，启动流程还会切换到 `mp_identity_app` 并通过数据库适配器补齐平台策略。仅支持角色切换时，适配器仍缺少直接写入策略的权限。

三个夹具改为继承 `mp_identity_app`，继续使用 `NOSUPERUSER NOBYPASSRLS` 的测试登录角色。复跑清单合同，17 项通过，5 项按原有宿主依赖标记跳过。

[执行回执](../handoff/TASK-SNAPSHOT-2026-12-04-tenant-approval-execution.md)
