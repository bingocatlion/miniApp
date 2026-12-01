# F5 构建矩阵的 Redis 进程夹具边界

F5 首轮三个 IM feature 作业在编译平台设备合同时报错。测试入口无条件编译独立网关夹具，链接了仅由 `redis-cache` 提供的 `mp_infra`，还重新导出了该 feature 下才存在的 `PackagedG4`。Rust 报告 E0432 和 E0433。 [首次运行](https://github.com/bingocatlion/miniApp/actions/runs/46557103026)

平台设备合同仅在打开 `redis-cache` 时编译外部网关和包内 G4 夹具。使用内置 Wire2 网关的合同覆盖 `im`、`im,mq-nats` 和 `im,scylla-backend`。若执行参数明确选择了外部网关，缺少 Redis feature 时立即报错，以便区分预发进程和内置进程的验收回执。

本地在 `im,mq-nats` 和 `diesel-backend,im,mq-nats,redis-cache,scylla-backend` 编译平台设备合同。关闭 Redis feature 时，真实 PostgreSQL 上的设备会话凭据、Wire2 认证和重连合同通过。完整矩阵以 [F5 检查表](../gates/G2-f2.md#f5-im-门禁) 的远端作业回执为准。
