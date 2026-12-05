# F5 8.4 独立 IM 网关万连接复测

`ce9a30b4` 的单台独立网关和独立 Auth 在本机运行，使用隔离 Docker PostgreSQL 17.12 与 Redis 7.4.12。SDK 通过真实 OAuth 和 WSS Noise XK 逐批建立 10,000 条认证连接，12 个网关 worker 服务全部设备。建连爬升 48.289 秒，认证连接同时在线 30.007 秒。设备登记峰值为 10,000，客户端断开后归零。 [实测回执](../../perf/baseline/im.json)

50 条私聊从发送请求到收件 SDK 应用更新的 p95 为 31.350 ms。100 个成功的本机 WebSocket 出站入队样本 p95 为 0.275 ms。供应商渠道离线通知送达仍由 F5 8.2 验收。回执记录源码提交、二进制摘要和 Docker 镜像 ID。 [复验命令](../detailed-design/ops/deployment.md#34-im-长连接和消息延迟基线)

第一次建库复现 Open Store 0100、Open File 0101 的迁移锁漏项。补齐四份 SQL 的哈希登记后，迁移锁验证通过，Open File、Open Store 和两连接的独立网关试运行均通过，随后执行万连接复测。 [迁移回归记录](../bugfix/BugFix-20261206-open-store-file-migration-lock.md)

F5 为 55/59。性能基线 PR #2 仍处于草稿状态，尚无评审结果。 [OpenSpec 任务](../../openspec/changes/f5-im-p2p-runtime/tasks.md) [基线评审 PR](https://github.com/bingocatlion/miniApp/pull/2)
