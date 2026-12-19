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

## 跨实例缓存预热

开发基准入口启用共享快照，并在计时前从另一实例读取全部 200 份热清单。旧构建在同行预热中新增 200 次 PostgreSQL 发布快照查询。运行器要求同行预热的回源增量为零。常规发布写路径的共享缓存启用按设计文档的失效接线前置条件管理。 [跨实例回归](../bugfix/BugFix-20261204-dist-benchmark-shared-snapshots.md)

## 30 分钟采样诊断

`d747d0b1` 镜像在禁用外部网络的容器内完成 60 秒冷缓存和 30 分钟混合场景。夹具为 20,000 个应用、100,000 台设备、三台 API 进程。回执与原始 k6 汇总及冷阶段检查点核对一致。 [采样回执](../gates/evidence/f3-dist-20261204-formal-attempt/receipt.json)

| 场景 | 实发请求/秒 | p50 / p95 / p99（ms） | 传输失败 |
|---|---:|---:|---:|
| PF-02 冷清单 | 300.02 | 2.50 / 4.89 / 15.22 | 0 / 18,001 |
| PF-01 混合清单 | 964.26 | 2.98 / 3942.03 / 5002.12 | 56,183 / 1,735,664 |
| PF-09 启动检查 | 485.34 | 5.43 / 3370.28 / 5001.44 | 23,947 / 873,612 |

冷缓存期间每个成功请求都回源，命中率 0%，未丢弃迭代，PostgreSQL 采样峰值为 50.39% 单核。混合阶段配置每秒 900 次热清单、100 次冷清单及 500 次启动检查，清单命中下界 89.65%，共丢弃 90,727 次迭代。三台 API 平均 CPU 为 55.17%、55.84%、55.61% 单核，PostgreSQL 采样峰值为 236.62% 单核。

混合场景未持续达到 PF-01 和 PF-09 的目标发包速率，F3 15.4 保持待验收。当前 k6 汇总只有全程计数，尚无法定位传输失败的发生时段和具体错误码。

### 分段复跑

运行器的 `--diagnostics` 按请求发起时间汇总热清单、冷清单和启动检查。30 分钟负载分为 30 个一分钟窗口，每个窗口记录请求数、等待响应 p95 及传输错误码计数。未知错误码汇入 `other`。`resourceSamples` 约每 10 秒记录 PostgreSQL CPU、活动会话等待分布及本机容器的 cgroup v2 资源计数。每次采样同时写入对应阶段的 `*-resources.jsonl`，便于在 k6 提前终止时保留已采集的资源数据。 [请求汇总代码](../../perf/k6/dist.js) · [资源采样代码](../../scripts/gates/dist-baseline.py)

沿用下方容器内回环命令，在 `docker create` 的镜像名之后追加 `--diagnostics`。短时诊断可同时传 `--warm-seconds 360`，冷阶段仍为 60 秒。报告保留 API 二进制、Python 运行器和 k6 脚本各自的 SHA-256，便于核对复用镜像时的实际执行版本。

六分钟短时诊断的冷阶段完成，记录了 18,001 次请求、零传输错误及 6 次资源采样。混合场景开始后，Docker API 曾无响应；恢复后取得容器 `oom` 事件和 k6 的 `-9` 退出状态。该短测没有暖阶段汇总，上一轮完整采样的传输失败仍需独立核验。

### 内存隔离与清单并发

后续短测给基准容器设置 4 GiB 内存上限、禁用容器交换空间，并给 k6 设置 `GOMEMLIMIT=1536MiB`。三分钟混合阶段峰值采样内存为 1.64 GiB，传输失败与 OOM 计数均为零。整段清单实发 998.97 请求/秒，共丢弃 187 次迭代，请求缺口集中在最后一分钟。启动检查实发 500.01 请求/秒。

`--manifest-vu-buffer-ms` 可单独调整清单场景的预分配虚拟用户。默认 500 ms。以 800 ms 试跑时，暖阶段的热清单和冷清单分别从 450 和 50 个预分配用户增至 720 和 80 个，启动检查仍为 250 个。`configuredVUs` 和 `peakActiveVUs` 随结果保存，配置速率仍为 900、100 和 500 请求/秒。 [k6 到达率和虚拟用户](https://grafana.com/docs/k6/latest/using-k6/scenarios/concepts/arrival-rate-vu-allocation/)

800 ms 的三分钟对照采样零传输失败、零 OOM，实发清单和启动检查分别为 992.89 和 498.61 请求/秒，共丢弃 1,531 次迭代。峰值活动虚拟用户 1,744，峰值采样内存 2.28 GiB。该轮的容器 CPU 压力更高，不能仅凭两轮数据把慢请求归因为某一项设置。下一轮以 500 ms 为对照，将 k6 的 `GOMAXPROCS` 设为 4 并复用原定负载。

在 4 GiB 容器、`GOMEMLIMIT=1536MiB`、`GOMAXPROCS=4` 和 500 ms 预分配下，三分钟混合短测达到清单 1,000.01 请求/秒和启动检查 500.00 请求/秒，清单命中下界为 89.9996%。两路均无迭代丢弃和传输失败，p95 分别为 4.68 ms 和 7.62 ms。峰值采样内存为 1.54 GiB，OOM 计数为零。正式复跑使用同一镜像、脚本和配置，冷阶段 60 秒、暖阶段 30 分钟。

### 正式复跑的内存诊断

正式复跑的冷阶段完成 18,001 次清单请求，速率 300.02 请求/秒，p95 2.80 ms，零失败。暖阶段最后一次采样在约 12 分 33 秒，之后 Docker 将该轮标记为 OOM，k6 退出 `-9`，暖阶段汇总缺失。F3 15.4 仍待验收。 [退出回执](../gates/evidence/f3-dist-20261204-oom-attempt/receipt.json)

为区分匿名内存和共享文件页，新增 cgroup v2 `memory.stat` 组成计数。下一轮复用同一镜像和负载参数，在 4 GiB 容器中将临时目录落到容器可写层。保留两轮分别采集的证据。 [诊断记录](../bugfix/BugFix-20261204-dist-diagnostic-windows.md#容器内存构成)

磁盘版冷阶段 295.48 请求/秒、272 次迭代丢弃，暖阶段约 6 分 43 秒后因 OOM 终止。容器共享内存维持约 142–143 MiB，临近终止时匿名内存约 3.32 GiB。新增逐进程常驻内存与线程采样，启动 600 秒分配器参数诊断。F3 15.4 继续等待达标的完整运行。 [磁盘版回执](../gates/evidence/f3-dist-20261204-disk-backed-oom/receipt.json)

`MALLOC_ARENA_MAX=2` 的 600 秒对照无 OOM，冷阶段达到 300.02 请求/秒且零迭代丢弃。暖阶段清单与启动检查实发 989.93 和 495.23 请求/秒，清单命中下界 89.94%，共丢弃 8,908 次迭代。继续用独立 Docker 数据卷对照临时数据库的文件系统，保留 PostgreSQL 持久化设置。 [对照回执](../gates/evidence/f3-dist-20261204-arena-pilot/receipt.json)

独立 Docker 数据卷对照出包达到每秒 995.41 次清单和 499.14 次启动检查，暖阶段在前两分钟出现速率缺口。新增单独存档的混合预热阶段，并以 60 秒冷测、120 秒预热和 1,800 秒正式暖测发起下一轮。 [数据卷回执](../gates/evidence/f3-dist-20261204-volume-pilot/receipt.json)

### 30 分钟暖测与独立冷测复验

完整场景在 4 GiB 容器正常退出，峰值采样内存 3.68 GiB，OOM 为零。该轮预热独立记录 120 秒，随后采集正式暖阶段 1,800 秒。两次测量复用了同一服务端镜像与 k6 工作负载，独立冷测使用全新 PostgreSQL 夹具。 [原始回执校验](../gates/evidence/f3-dist-20261204-volume-formal/receipt.json)

- PF-01 暖清单实发 996.71 请求/秒，p50 / p95 / p99 为 1.75 / 339.57 / 1978.78 ms，54 次传输失败，清单快照命中率下界为 89.92%。
- PF-09 启动检查实发 498.76 请求/秒，p50 / p95 / p99 为 4.34 / 210.83 / 1693.27 ms，90 次传输失败。混合阶段共丢弃 8,162 次迭代，三台 API 的 CPU 分别为 46.50%、46.95%、46.95% 单核。
- PF-02 连续场景冷测为 288.35 请求/秒，丢弃 700 次。独立冷测为 297.17 请求/秒，p50 / p95 / p99 为 2.02 / 6.86 / 983.43 ms，丢弃 171 次。独立冷测命中率 0%，零传输失败，PostgreSQL CPU 样本峰值为 42.40% 单核。

暖测有 143 次传输失败集中在第 60–120 秒和第 660–720 秒。两段均观察到 PostgreSQL `LWLock:WALWrite` 的峰值 29 个等待会话。延迟缺口与该等待在同一时段出现，下一轮继续核对 WAL 同步耗时与请求排队。受影响的阶段仍未持续达到配置速率，15.4 保持待验收。

F 阶段的 [分发性能基线](../../perf/baseline/dist.json) 已入库。PF-01 与 PF-09 使用最近的正式 30 分钟暖测，PF-02 使用同一镜像的独立数据卷对照，其中实发 300.02 请求/秒，零丢弃，PostgreSQL CPU 样本峰值为 74.41% 单核。基线同时保留 297.17 请求/秒的独立复测结果及各轮证据。

### 短测 WAL 同步复验

同镜像在独立 Docker 数据卷启用 WAL 计时。120 秒预热零丢弃。180 秒暖测前两分钟各发出约 90,000 次请求，最后一分钟下降到 76,529 次并发生 11,753 次传输失败。第 160–170 秒和第 170–180 秒的平均每次 WAL 同步分别为 9.66 ms 和 10.22 ms。暖测期间的语句快照记录到启动授权加锁产生约 23.0 MB WAL，票据插入产生约 51.9 MB。延迟尖峰与 WAL 同步耗时升高同时出现，持续负载验收保持开放。 [短测回执](../gates/evidence/f3-dist-20261204-wal-timing-pilot/receipt.json)

## 本机复跑

需要 k6 2.4.0、Python 3.9 或更新版本、`psql` 和 Docker。示例使用独立 Cargo 目标目录与 dev profile，关闭调试符号。

```sh
export CARGO_TARGET_DIR="$PWD/target/f3-dist-baseline"
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo build --locked -p mp-server --no-default-features \
  --features miniapp-distribution,redis-cache --bin mp-server
cargo build --locked -p mp-migrate --bin mp-migrate
MP_TEST_PG_STAT_STATEMENTS=1 scripts/migrate/test-env.sh run -- \
  python3 scripts/gates/dist-baseline.py \
  --server "$CARGO_TARGET_DIR/debug/mp-server" \
  --migrate "$CARGO_TARGET_DIR/debug/mp-migrate" \
  --k6 "$(command -v k6)" --output output/f3-dist-baseline
```

回执写入输出目录的 `receipt.json`，每个场景完成后更新一次。夹具与 API 进程退出后清理。使用 `--warm-seconds`、`--cold-seconds` 或 `--scale` 可缩短诊断试跑。使用 `--warmup-seconds 120` 追加单独记录的混合预热，正式暖阶段仍使用 `--warm-seconds` 指定的完整时长。

使用 `--phase cold` 或 `--phase warm` 复验单项，分别为每次运行使用独立的输出目录和一次性数据库。默认 `--phase all` 先冷测再暖测。`scheduledPhases` 记录该轮的预定阶段，`phases` 记录已完成的阶段。性能报告引用每次运行的原始回执及相同的服务端二进制指纹。

## 容器内回环复跑

经 Docker Desktop 发布端口运行的 Release 短测仍有大量传输超时。容器内回环路径让三台 API、k6、PostgreSQL 和 Redis 在同一个 Linux 网络命名空间运行。运行时使用 `--network none`，仅开放容器内回环。服务冒烟已核对 PostgreSQL 17 与 `pg_stat_statements`、进程 CPU 采样、Redis 7，以及删除冷键后保留热键。使用桥接网络启动时，夹具在写入数据库前拒绝执行。

校验与镜像架构一致的 k6 2.4.0 Linux 二进制，将 `k6_dir` 指向存放该 `k6` 文件的目录。现有 Dimina 检出中的样例 ZIP 和同目录的 `config.json` 一起拷入构建上下文，供种子命令核对应用和版本。

```sh
k6_dir=/path/to/unpacked/k6-linux
context_dir="$(mktemp -d)"
revision="$(git rev-parse HEAD)"
git archive "$revision" Cargo.toml Cargo.lock rust-toolchain.toml crates db \
  sdk/core sdk/bindings-ffi sdk/bindings-dart/native sdk/bindings-wasm \
  sdk/c-abi-core sdk/bindings-harmony sdk/third_party tools \
  docs/contracts docs/detailed-design/db/rls-exempt.json \
  docs/detailed-design/sdk/host-launch.md docs/server/README.md \
  scripts/gates/dist-baseline.py perf/k6 | tar -x -C "$context_dir"
sample_dir=dimina/shared/jsapp/wx92269e3b2f304afc
mkdir -p "$context_dir/$sample_dir" output/f3-dist-baseline
cp "$sample_dir/wx92269e3b2f304afc.zip" "$sample_dir/config.json" "$context_dir/$sample_dir/"
docker build --build-context k6="$k6_dir" --build-arg SOURCE_REVISION="$revision" \
  -t miniapp-f3-dist-benchmark:local -f "$context_dir/perf/k6/Dockerfile.dist" "$context_dir"
container="$(docker create --network none --tmpfs /tmp:size=3g,mode=1777 \
  miniapp-f3-dist-benchmark:local)"
docker start -a "$container"
docker cp "$container:/output/." output/f3-dist-baseline/
docker rm -v "$container"
```

容器内的 PostgreSQL CPU 由 Linux 进程计数器计算，涵盖 postmaster 及其工作进程。Docker 构建阶段安装工具依赖，压测流量限于容器内部。
