# F3 启动票据签发合并数据库往返

启动票据仓储在同一条 PostgreSQL 语句中完成授权锁定和摘要插入。语句先调用 `mp_dist.lock_launch_device` 核查实时租户、宿主和设备状态，再从允许签发的授权行写入票据。在授权行持锁期间少一次应用到数据库的往返。响应使用 PostgreSQL 返回的到期时间。 [启动检查设计](../detailed-design/services/mp-dist.md)

在本机 Docker PostgreSQL 上，修复前的 Diesel 采样观察到分别执行的授权锁定和插入两条语句，单语句断言失败。修复后观察到一条同时执行授权锁定和插入的语句，租户事务深度为 1。受限分发账号通过并发设备撤销、租户暂停、时间溢出、写入失败回滚、摘要和到期清理回归。三组共 20 项通过。 [实库合同](../../crates/mp-server/tests/launch_check_device_postgres_contract_test.rs)

HTTP 短测在 macOS 运行三个关闭调试信息的开发版 API 进程及 k6，使用本机 Docker PostgreSQL 17.12、Redis 7.4.12 和独立数据库卷。PostgreSQL 的 `fsync` 与 `synchronous_commit` 均开启。夹具包含 20,000 个应用和 100,000 台设备。60 秒冷测完成 18,000 次读取，每秒 300 次，缓存命中率为 0%，零失败、零丢弃。 [短测原始回执](../gates/evidence/f3-launch-ticket-statement-20261210/http-pilot.json)

20 秒预热后的 60 秒混合短测实发清单 999.03 次/秒、启动检查 500.02 次/秒。全部 30,001 次启动检查返回允许启动和有效形状的 `mplt_`。清单与启动检查的 p95 分别为 470.86 ms 和 383.37 ms，清单命中率下界为 90.01%。两路零失败，混合阶段共丢弃 59 次迭代。持续 30 分钟的分发混合负载继续由 F3 15.4 验收。 [OpenSpec 清单](../../openspec/changes/f3-identity-base/tasks.md)
