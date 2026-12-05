# f4 分析存储任务快照

本机交接路径中的 UakWeb 和上游服务目录不存在。复查 `miniApp` 的新增历史与 `zymi-windows` 本机检出，确认当前适配器文件从 F4 重写提交加入。ADR-0009 已记录 D4 的来源核对及 PR 说明草稿，10.1 的 PR 记录仍待验收。 [来源说明](../adr/0009-analytics-backends-reimplementation.md#pr-来源说明草稿)

11.1 在 `analytics-duckdb` 下提供 `DuckDbAnalyticsStore`。本机用锁定 DuckDB 2.0.0 的动态库运行验证。初始化事务创建 `events`、`_meta` 和租户时间索引；读取通过同实例的独立连接和数据库只读事务执行。

RED 在真实构建中触发初始化未实现桩。运行测试覆盖重开后保留数据、拒绝读取路径的写入、建索引失败回滚和非法目录。

12.1 提供 `ClickHouseAnalyticsStore`。单实例和集群模板共用列定义与键。实库证明两次建表结果一致，并用两条同设备启动事件得到 DAU 1、启动次数 2。Rust 驱动使用显式 LZ4 兼容较新服务端。

两个分析 feature 同开，本机单元测试 15 例及 ClickHouse 实库合同 1 例通过。ClickHouse 单节点容器验收和 SA-05 双后端读写对照待补。来源与实现取舍见 [ADR-0009](../adr/0009-analytics-backends-reimplementation.md)。

11.2 已用 DuckDB 2.0.0 实库验证。Appender 与 `last_flush_id` 同事务，重开后同批重放与区间交叠不增行。用 outbox ID 唯一索引识别已写入事件，允许 PostgreSQL 延迟提交较小 ID。模拟检查点约束失败时 Appender 刷入的行一并回滚。补充启动、四种更新事件、批大小和顺序契约。DuckDB 专项共 7 例通过。

12.2 已用 ClickHouse 26.12.1.363 单节点实库验证。RED 在 `launch_replay_does_not_inflate_events_or_materialized_views` 命中 `todo!`。GREEN 中，模拟事件写成功而 `mp_flush_log` 约束拒绝水位推进；重开后用范围更大的批次重放，明细和启动视图均为 7 条贡献，DAU 为 1 个设备，最终水位 30。单节点启用服务端 dedup，ID 摘要区分边界相同的不同批次。两个分析 feature 同开，ClickHouse 实库合同 2 例通过，带独立 PG17 fixture 的 `mp-server --lib` 347 例通过。24.x 容器和副本切换未验收。

10.4 的 CT-24 在 PG17 验证。RED 阶段跨事务重传得到 2 行，预期 1 行。0021 让触发器按租户原子占键，并逐键处理旧 outbox 记录。CT-24 3 项、outbox relay 5 项、分区维护 3 项、迁移合同 16 项已通过。0015 等历史迁移保持原哈希。

11.3 已在 DuckDB 2.0.0 验证。SA-05 fixture 覆盖重复设备、跨日、跨宿主、跨版本、跨租户、保留期 7 天边界与第 1001 个分组。RED 在 `query DuckDB active devices` 桩失败。GREEN 中 DuckDB SA-05 两项合同通过，带 PG17 的 `mp-server --lib` 345 项通过。聚合条件按授权范围构造，值通过参数绑定，结果按固定顺序返回。

10.2 和 12.3 的 ClickHouse RED 在 `query ClickHouse active devices` 桩失败。GREEN 中相同事件集的六项指标与 DuckDB 逐项一致，覆盖 UTC 当天的物化视图和可见历史明细、跨租户同散列、D30 已观察结果及 8 天事件的 ClickHouse 读可见性。双分析 feature 同开通过 347 项库测试、3 项 SA-05 合同和 2 项 ClickHouse schema/批写合同。集群和 ClickHouse 24.x 容器仍待实测。

11.4 的 RED 在 `apply daily DuckDB retention and weekly checkpoint` 桩失败。DuckDB 2.0.0 通过每租户日频、精确保留界线、检查点周频以及重开和套餐升级后重放。SA-05 对 ClickHouse 明细执行实际 TTL 合并，并对照两端均看不到 8 天前的事件。双 feature 通过 348 项库测试和 5 项实库契约。

10.6 已接入 `mp-server serve` 的配置校验。RED 中 `api` 加 DuckDB 进入后续初始化并退出 101。GREEN 中实际进程在初始化依赖前退出 2。默认 feature 通过 340 项库测试和 4 项启动合同，双分析 feature 通过 350 项库测试和 2 项启动合同。

下一阶段接入 PostgreSQL flusher。flusher 需要逐条标记实际处理 ID、定期调用 DuckDB 保留清理并联动清理孤立去重键。f2 14.2 继续跟踪完整 G4。

12.4 已添加 `analytics` profile，默认只在 loopback 发布 HTTP 28123 和 native 29009。Compose 配置检查通过，且默认无 profile 时没有 ClickHouse 服务。支持配置鉴权的 5 项 ClickHouse 和 SA-05 契约在原生 26.12.1.363 通过。当前 `docker info` 和 `docker version` 的服务端请求超时，实际 24 容器启动仍待验收。

10.3 扩展公共读写 trait，与 DuckDB、ClickHouse 和 `NoopAnalytics` 接通。归一化事件覆盖目录中的 SDK 和业务变体，旧用户活动 API 保留。RED 分别触发批写和归一化未实现桩。默认 `cargo check -p mp-server --locked` 验证编译，双分析 feature 通过 355 项库测试和 7 项契约。两种实库均验证登录记录重放和脱敏。下一阶段由 10.5 把相同入口接到 PostgreSQL outbox lease worker。

10.5 的 PostgreSQL worker 核心已落地。RED 触发 `flush PostgreSQL analytics outbox rows under the lease`。GREEN 验证 5000 行分批故障重试和恢复、坏消息计数、60 秒上限、栅栏与 `SKIP LOCKED`、关闭模式的 7 天清理。0022 的 worker-only 查询只返回套餐保留天数，17 项迁移契约通过。

10.5 启动接线已完成。RED 触发配置后端的探针桩。GREEN 使用 `AnalyticsRuntime` 统一后端、worker 和 readiness。PG17 与 DuckDB 2.0.0、带鉴权的 ClickHouse 26.12.1.363 实测投递，同时验证 DuckDB 自动保留清理、角色注册、后端不可用时非阻塞降级。默认组合通过 344 项库测试和 12 项契约，双分析 feature 通过 355 项库测试和 18 项契约。ClickHouse 24.x 容器及远端 CI 验收仍待进行。

13.2 已完成。RED 在 PostgreSQL 事务写入和 flusher 确认之后触发双存储扫描桩。GREEN 从新建的 DuckDB 和 ClickHouse 数据库发现表并扫描所有列，核对 `MiniAppLaunch` 与 `ConsoleLogin` 的两条记录和预期 HMAC，未发现 `MP_SENTINEL_`。源 outbox 明确校验了两个原始标识，也验证跨事务重复投递去重。双分析 feature 的严格测试通过 20 项契约，下一步接入 `analytics-parity` CI 作业。

13.1 已接入 Rust workflow。`analytics-parity` 使用项目的 `analytics` compose profile 启动 ClickHouse 24，复用 `test-env.sh` 的一次性 PG17，在严格模式运行 SA-05、CT-24、schema、flusher 及 readiness 合同。作业失败时输出 ClickHouse 日志并清理独立项目的容器与卷。配置和命令已本地核对。远端 GitHub Actions 的 Rust workflow 为 `disabled_manually`，因此 13.1 的 CI 验收仍待完成。

## 2026-12-05 ClickHouse 24 容器

F4 12.1 已通过。编译仓库中的 DDL 渲染函数，单节点、集群模板的列布局一致。ARM64 ClickHouse 24.10.2.80 用 `analytics` profile 启动并通过回环 HTTP 鉴权。两轮建表后读到事件表、启动视图、活跃设备视图和水位表。事件表按月分区，排序键以租户开头，TTL 引用 `retention_days`。首次插入三条事件，两个视图分别返回一个活跃设备和两次启动。 [容器回执](../gates/evidence/f4-clickhouse-compose-schema-20261205/receipt.json)

直接重放 `INSERT SELECT` 时，事件表仍有三条记录，启动视图计数增至四。应用写入路径会先读回已写入的 outbox ID，再写入缺失行。

F4 12.4 通过。在同一 Compose profile 上执行原生 Rust 客户端的两项实库契约，分别验证重复建表与批次重放。模拟水位写入失败，重开存储后重放并补写缺失 ID，最终记录七次启动、一个活跃设备，水位为 30。两项均零失败、零忽略，独立测试容器及卷已清理。13.1 继续验收双后端门禁。 [Rust 容器回执](../gates/evidence/f4-clickhouse-compose-rust-20261205/receipt.json)

## 2026-12-05 分析双后端本地门禁

按 CI `analytics-parity` 的命令使用本机 Compose ClickHouse 24.10.2.80、同一 Rust 进程集成的 DuckDB 及隔离 PostgreSQL 17。首轮在 API 启动时因测试登录缺少身份角色而退出。按实际 Casbin 启动路径补齐受限夹具后，六个测试目标共 22 项通过，零失败、零忽略。SA-05 的六项指标逐项相等，CT-24 验证同租户已提交事件去重。脱敏、flusher 恢复及 ClickHouse 断线前后的实际 HTTP 就绪合同同时通过。远端 Rust 作业仍待验收。 [门禁回执](../gates/evidence/f4-analytics-parity-compose-20261205/receipt.json)

13.3 的本地全 feature 编译和严格 Clippy 已通过。首轮检查在库阶段报告 69 条诊断，修复后保留排序方向、错误行为和公开默认值。消息总线投递保证枚举沿用公开 Rust 名称和序列化值，仅对此枚举保留命名 lint 例外。双后端与 PG17 的 20 项严格契约再次通过，消息队列指标 4 项与 CI 脚本回归 11 项通过。`test-features (all)` 已加入严格 Clippy，远端 CI 证据仍待补齐。排查记录见 [BF-20261124-12](../bugfix/BugFix-20261124-all-features-clippy.md)。

D-9 的 DuckDB 静态构建已验证。`json` feature 编入引擎与 JSON 扩展。绑定版本锁定为 1.20000.0，化解与 SDK 依赖的 SHA-2 解析冲突。原生包版本字符串为 `v2.0.0-dev88614`，其源码提交与 `v2.0.0` 标签一致。由动态库创建的数据库可被静态构建读写，更新后的查询结果和水位也能被原动态库读回。最终锁文件通过双后端 20 项严格契约。 [BF-20261124-13](../bugfix/BugFix-20261124-duckdb-bundled-resolution.md)
