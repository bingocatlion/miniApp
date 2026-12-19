# 分发能力压测的分段诊断

F3 30 分钟混合场景报告了 80,130 次传输失败及 90,727 次丢弃迭代。运行器此前只输出全程汇总，无法把故障与热清单、冷清单、启动检查及同一时段的资源压力对应起来。 [原始场景结果](../handoff/TASK-SNAPSHOT-2026-12-04-f3-dist-baseline.md#30-分钟采样诊断)

新增 `--diagnostics`，记录分时段请求计数、等待响应 p95、有限的传输错误码及 PostgreSQL 活动等待和容器资源计数。按请求发起时间归属窗口，冷清单每轮逐份读取的逻辑和三个场景的配置负载沿用原运行器。全程的丢弃迭代继续单独记录。报告不含 URL、签名、查询正文或令牌。 [k6 汇总](../../perf/k6/dist.js) · [运行器](../../scripts/gates/dist-baseline.py)

本地回环探针在无监听端口复现连接拒绝。修复前聚合回执缺少窗口。修复后热清单、冷清单和启动检查的窗口分别记录 `1212`，窗口请求数与全程请求数一致。真实 PostgreSQL 17、Redis 7 和三台 API 的冷阶段回执记录了 18,001 次清单请求、零传输失败、一个完整请求窗口和 6 条资源采样。 [回环探针](../../perf/k6/dist-diagnostic-probe.py) · [k6 错误码](https://grafana.com/docs/k6/latest/javascript-api/error-codes/) · [复跑说明](../handoff/TASK-SNAPSHOT-2026-12-04-f3-dist-baseline.md#分段复跑)

Docker 恢复响应后，六分钟短测的容器事件记录显示 `oom`，k6 暖阶段以 `-9` 退出。随后用 5% 速率执行独立冷、暖烟测，两阶段的资源 JSONL 与汇总逐条一致，分窗口计数与全程请求数一致，丢弃迭代均为零。

## 清单虚拟用户的预分配

加上容器内存上限后，三分钟混合短测零 OOM 和零传输错误，清单仍丢弃 187 次迭代，请求缺口集中在最后一分钟。清单场景原有固定预分配系数，报告也没有保存其配置。增加 `--manifest-vu-buffer-ms` 后，用 k6 `inspect` 验证默认的清单预分配为 450/50，800 ms 配置下为 720/80。两套配置的三个场景速率与启动检查分配一致。 [回环与配置探针](../../perf/k6/dist-diagnostic-probe.py) · [k6 丢弃迭代](https://grafana.com/docs/k6/latest/using-k6/scenarios/concepts/dropped-iterations/)

800 ms 的本地实测验证了预分配与峰值并发字段。三分钟混合场景零传输失败、零 OOM，丢弃 1,531 次迭代。默认值继续为 500 ms，F3 正式长测仍须满足持续负载要求。 [对照结果](../handoff/TASK-SNAPSHOT-2026-12-04-f3-dist-baseline.md#内存隔离与清单并发)

## 容器内存构成

同配置的正式复跑在暖阶段触发 OOM。最后一次资源采样在 752.993 秒，73 条资源记录的峰值为 4,256,718,848 字节，k6 最终退出 `-9`。该轮生成了冷阶段回执。 [退出回执](../gates/evidence/f3-dist-20261204-oom-attempt/receipt.json)

诊断的 `containerCgroup.memoryStatBytes` 读取 cgroup v2 的匿名内存、文件页、共享内存、内核内存、套接字和非活跃文件页。Linux 的 `shmem` 属于 `file` 的细分，两者单独记录。测试夹具验证了内存总量、OOM 和构成字段。下一轮保持镜像、限额和负载配置，使用磁盘支撑的容器临时目录，观察文件页和共享内存。 [运行器](../../scripts/gates/dist-baseline.py)

## 进程内存归属

磁盘版长测的冷阶段实发 295.48 请求/秒，丢弃 272 次迭代。暖阶段最后记录在 402.756 秒，匿名内存达到约 3.32 GiB，随后 k6 被 OOM 终止。共享内存整段约 142–143 MiB。贴近内存上限时，k6 匿名 PSS 约 1.48 GiB，三台 API 各约 0.51–0.53 GiB。 [磁盘版退出回执](../gates/evidence/f3-dist-20261204-disk-backed-oom/receipt.json)

诊断采样现在按 k6 和三台 API 保存匿名、文件、共享 RSS 与线程数。进程退出时保留空值。每进程 RSS 与容器 cgroup 计数各自保留，便于对照应用进程的增长时点。以 `MALLOC_ARENA_MAX=2` 启动 600 秒单参数诊断，对照相同 4 GiB 限额、磁盘临时目录和配置负载。

600 秒对照完整退出且无 OOM，容器峰值约 3.31 GiB。暖阶段清单和启动检查分别实发 989.93 与 495.23 请求/秒，迭代丢弃 8,908 次。三个 API 达到 522、522、523 个线程，PostgreSQL 单次采样最多观察到 11 个 `LWLock:WALWrite` 等待。传输失败集中在 0–60 秒和 480–540 秒。 [对照回执](../gates/evidence/f3-dist-20261204-arena-pilot/receipt.json)

## 数据卷对照与独立预热

独立 ext4 数据卷对照保持 `fsync=on`、`synchronous_commit=on` 和 `fdatasync`。暖阶段清单与启动检查实发 995.41 和 499.14 请求/秒。共丢弃 3,272 次迭代，出现 1 次传输失败，容器峰值约 2.96 GiB。速率缺口集中于前 120 秒，其后 480 秒完成 480,002 次清单和 240,001 次启动检查。 [数据卷回执](../gates/evidence/f3-dist-20261204-volume-pilot/receipt.json)

`--warmup-seconds` 可在冷测后追加同配置的混合预热，独立生成 `warmup-k6.json`、资源记录和回执阶段。正式暖阶段重新准备缓存，再计满既定时长。阶段编排回归验证默认两阶段，以及追加 120 秒时保留冷测 60 秒和正式暖测 1,800 秒。 [运行器](../../scripts/gates/dist-baseline.py)

## 单阶段复跑

正式暖测启动前的冷测只发出 17,301 次请求，丢弃 700 次迭代。独立复跑须从新夹具开始。阶段编排测试先复现请求单独执行 PF-02 时误加入暖负载。`--phase cold` 现仅执行 PF-02，`--phase warm` 可运行独立预热和完整混合阶段。回执的 `scheduledPhases` 记录预定时长，结束后由 `phases` 提供实际结果。 [阶段编排回归](../../perf/k6/test_dist_baseline_resources.py)

## WAL 写入诊断

已完成的 30 分钟暖测中，143 次传输失败集中在两个分时窗口，两段 PostgreSQL `WALWrite` 等待都达到 29 个会话。之前的样本只有瞬时等待人数。新回归先证明资源样本无法独立保存 WAL 统计，再补齐与等待同次查询的写入、同步、耗时、字节和重置时间。

`--inside-container --diagnostics` 启用本轮 PostgreSQL 的 `track_wal_io_timing`，两个持久性开关沿用数据库配置。`postgresWal` 是累计观测值。计算区间增量时先确认 `resetAt` 相同，再以同步耗时增量除以同步次数增量。外部夹具的计时配置由现有 PostgreSQL 管理，`timingEnabled` 表示是否记录了耗时。 [PostgreSQL 17 监控统计](https://www.postgresql.org/docs/17/monitoring-stats.html#MONITORING-PG-STAT-WAL-VIEW)
