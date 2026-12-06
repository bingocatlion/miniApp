# F5 8.4 独立网关首次推送意图提交耗时

既有离线派发数据计量事务内的推送意图 INSERT。新增提交样本从解析宿主的数据库范围开始，到 PostgreSQL 确认消息事务提交结束。它按事务记一次，仅计入实际生成接收方推送意图的新消息。幂等重放、自发自收和事务失败都没有提交样本。WebSocket 入队、意图 INSERT 与事务提交继续各自记录。 [复跑命令](../detailed-design/ops/deployment.md#34-im-长连接和消息延迟基线)

两连接对照中，旧网关成功发送三条消息并记录三次 INSERT，提交样本为零，因此验收失败。加入观测后，同一合同记录三次 INSERT 和三次提交。默认 tmpfs 的万连接对照保持 30.006 秒，50 条私聊的送达、意图插入和事务提交 p95 分别为 26.784、0.844 和 18.278 ms。

测试脚本支持一次性 Docker 数据卷。默认合同仍使用 tmpfs，卷模式用于测量磁盘环境下的提交时延。卷随对应容器的回收而删除。 [测试环境](../../scripts/migrate/test-env.sh)

Docker 卷使用 PostgreSQL 17.12。运行时核对 `fsync=on`、`synchronous_commit=on` 和 `full_page_writes=on`。单网关保持 10,000 条已认证连接 30.011 秒，50 次消息的送达、意图 INSERT 和事务提交 p95 分别为 **108.029 ms、4.199 ms 和 93.190 ms**。WebSocket 出站入队 p95 为 0.345 ms，断开后设备登记归零。测试退出状态为 0，匿名卷和临时容器已回收。 [结构化基线](../../perf/baseline/im.json)

tmpfs 万连接对照的测试进程成功退出，启动脚本在运行期间被更新，退出日志出现 `rc: unbound variable`。本机确认该批容器已回收。Docker 卷复测期间脚本保持稳定，启动、执行和回收均通过。磁盘清理发生在采样结束后。

独立进程的四项回归通过，覆盖跨节点收发及断线补齐、两种停机配置、进程退出后的派发意图接管。

F5 为 55/59，8.4 继续等待基线评审。三通道真机通知送达时延由 8.2 验收。 [本机回执](../gates/evidence/f5-offline-dispatch-commit-20261206/receipt.json) [基线评审 PR](https://github.com/bingocatlion/miniApp/pull/2)
