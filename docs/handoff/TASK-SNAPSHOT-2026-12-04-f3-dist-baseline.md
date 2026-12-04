# F3 分发热路径性能基线

F3 15.4 使用本机 Docker 的一次性 PostgreSQL 和 Redis，配合三台监听回环地址的 API 进程。报告区分短时试跑和设计要求的完整采样。F 阶段记录观测结果，MVP4 按容量与延迟阈值验收。

## 场景与夹具

- PF-01 与 PF-09 同时运行 30 分钟，每秒 900 次热清单、100 次冷清单和 500 次签名启动检查。
- PF-02 独立运行 60 秒，每秒读取 300 份不同发布的冷清单。
- 夹具包含 200 个租户、20,000 个应用、100,000 个设备和相应令牌。官方样例走真实发布入口。批量生成的其他发布用于测量清单响应，包下载由专门的样例验收覆盖。启动检查使用样例宿主的 5,000 个设备。
- 清单成功条件包含签名下载地址，启动检查须返回正确应用并签发 `mplt_`。回执记录 HTTP 请求数、结果校验失败数、传输失败数、丢弃迭代、三实例 CPU、PostgreSQL CPU 样本及延迟分位数。CPU 以单核为 100%。
- 缓存命中率由 `pg_stat_statements` 计数验证。用成功清单数扣除全部发布快照查询数计算下界。启动检查也会访问该快照，计入全部查询使下界偏保守。冷阶段为每次清单读取不同应用，混合阶段每 150 秒清理测试命名空间内的冷发布 Redis 键。

## 首轮负载复跑

单节点 Redis 连接复用修复后，20 秒冷阶段处理 6,001 份清单，实际吞吐为 300.05 请求/秒，零失败和丢弃。6,001 次 PostgreSQL 发布快照查询确认缓存命中率为 0%。Redis 期间接收 4 个新连接。

35 秒混合阶段清单为 901.14 请求/秒，启动检查为 466.06 请求/秒。k6 丢弃 4,650 次迭代，成功清单的快照命中下界为 83.28%。该轮定位并验证了 Redis 短连接修复。F3 15.4 仍需在实发负载达到设计速率后完成 30 分钟记录。 [Redis 修复](../bugfix/BugFix-20261204-standalone-cache-connection-reuse.md)

## 本机复跑

需要 k6 2.4.0、Python 3.9 或更新版本、`psql` 和 Docker。示例使用独立 Cargo 目标目录与 dev profile，关闭调试符号。

```sh
export CARGO_TARGET_DIR="$PWD/target/f3-dist-baseline"
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo build --locked -p mp-server --no-default-features \
  --features miniapp-distribution,redis-cache --bin mp-server
cargo build --locked -p mp-migrations --bin mp-migrate
MP_TEST_PG_STAT_STATEMENTS=1 scripts/migrate/test-env.sh run -- \
  python3 scripts/gates/dist-baseline.py \
  --server "$CARGO_TARGET_DIR/debug/mp-server" \
  --migrate "$CARGO_TARGET_DIR/debug/mp-migrate" \
  --k6 "$(command -v k6)" --output output/f3-dist-baseline
```

回执写入输出目录的 `receipt.json`，每个场景完成后更新一次。夹具与 API 进程退出后清理。使用 `--warm-seconds`、`--cold-seconds` 或 `--scale` 可缩短诊断试跑。
