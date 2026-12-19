# Tasks

## 1. 统一适配器配置与启动校验（第 11 周，BE2）
- [x] 1.1 在 `AppConfig` 增加 `adapters.{storage,cache,mq,search,analytics,audit}` 段并从 `*_BACKEND` 读取；依赖：f2 任务 2.1、3.3；验证：L0 `should_parse_all_backend_values_from_env` 通过
  - 六类环境变量进入统一配置。旧存储、搜索、分析和审计字段沿用各层的覆盖顺序，并同步给现有运行时调用方。
- [x] 1.2 实现 `adapters::validate`：值非法或所需 feature 未编译时返回含配置键与 feature 名的错误并在 `main.rs` 启动序列中调用；验证：L2 `should_fail_startup_when_backend_feature_missing`（以 `--no-default-features` 构建配置 `direct_s3`）通过
  - 启动进程验证缺少 S3 feature 的 direct 和 proxy 模式、未知配置、Redis 与 NATS 的缺失 feature。另验证编译进当前进程的选择通过校验。
- [x] 1.3 就绪检查接入 `storage`、`audit`（阻塞）与 `redis`、`search`、`analytics`（`degraded` 不阻塞）的各适配器健康探针；依赖：f2 任务 5.14；验证：L2 依赖逐个停机时 `/ready` 状态码与 `checks` 字段符合 spec
  - 两种 S3 模式通过真实 MinIO 验证断线返回 503、恢复返回 200。PG17 审计表的追加权限和序列权限逐项撤销时返回 503，重新授权后返回 200。Redis、Typesense、Meilisearch 和 ClickHouse 的真实 API 进程已验证离线启动及运行中断线均返回 200 和 `degraded`，连接恢复后相应检查变回 `ok`。
- [x] 1.4 写入 design.md「Migration Plan」第 2 步配置键到 `config/default.toml`、`config/development.toml` 与部署文档样例；验证：`config_load_test` 读取默认配置文件无缺键
  - 搜索索引前缀、领取批次、死信阈值和旧索引保留期已补入配置样例。PG17 验证批大小 1、死信阈值 2，并使用真实引擎验证 24/48 小时退役记录。
  - 分析配置样例及运行接线已补齐，出站投递和整月清理共用保留值。
  - Redis 和 CDN 的可选配置已补齐两个 TOML 样例。真实 API 与 Redis 验证 TOML 与 APP 变量对应的物理键和 TTL，`config_load_test` 十二项通过。

## 2. 对象存储：后端一致性与对象键（第 11 周，BE2）
- [x] 2.1 把上游 `storage_integration_test` / `storage_parity_contract_test` 改写为 `tests/contract/storage.rs` 的工厂化契约测试（依赖：f2 任务 4.3），覆盖 spec 所列全部操作，`local` 与 MinIO（`proxy_s3`、`direct_s3`）三后端实例化；验证：`test-env.sh run -- cargo test --test storage_contract_test` 三后端全绿
  - 已建立三后端共享契约。真实 MinIO 代理与直连用例复现对象缺失被包装为通用错误，修正后与本地存储一致，覆盖普通、流式和范围读取及元数据。
  - 三后端共享流式读写与范围契约。核对 1 MiB 内容、大小和元数据，验证实际结束位置、开放范围、超界、倒序与空对象校验。
  - 三后端已验证乱序分片上传、分片清单、合并内容、重复取消及上传结束后的错误类别。三种后端均用真实 HTTP 验证预签名上传、下载和分片，并核对分片 ETag、完成产物、过期及应用上传限制。实际 API 进程完成本地签名传输。隔离原生 MinIO 执行同一契约目标。
- [x] 2.2 实现 `ObjectKey::{package, user_file, export}` 构造器（显式租户参数），替换代码中手拼对象键；验证：L0 键格式用例与 `grep -rn '"packages/' crates/` 只出现在构造器内
  - 三种构造器均显式接收租户 UUID。测试核对键格式、不同租户作用域和无效相对名称。包键字面格式仅出现在构造器，真实三后端 HTTP 契约使用生成的文件键。
- [x] 2.3 将存储不可达纳入就绪检查 `.probe`；验证：L2 MinIO 停机时 `/ready` 503 且 `checks.storage` 失败
  - 本机隔离 MinIO 通过受控连接供 proxy 和 direct S3 使用。缺少探针对象时为 200，断开 MinIO 连接后为 503 且 `checks.storage.status=down`。

## 3. CDN 签名 URL（第 11 周，BE2）
- [x] 3.1 实现 `CdnSigner::sign`（`exp` 60s 向上取整、HMAC 规范串、未配置 CDN 时回落存储预签名）与 `verify`；验证：L0 `exp` 取整（1000s + 600 → 1620）、同分钟同 URL、回落分支 600s 后被拒（MF-17）通过
  - 单对象 CDN 签名已覆盖 HMAC 规范串、分钟首尾一致、下一分钟换期、有效及到期边界。无 CDN 时按原样把 600 秒交给存储。推进校验时钟验证 MF-17 到期拒绝，原生 MinIO 与本地三后端均通过实际 HTTP 回落读回。
- [x] 3.2 实现 `sign_prefix`（`/_s/{exp}/{sig}/{prefix}`、未配置 CDN 返回 unsupported）与前缀校验函数；验证：L0 前缀内路径通过、前缀外路径失败用例通过；f3 任务 11.5 接入后 MF-12 通过
  - L0 独立 HMAC 向量和目录边界已通过，覆盖到期、相邻目录、UTF-8 编码资源、查询参数和无 CDN 错误。MF-12 在 f3 清单接线后验收。
- [x] 3.3 实现 `KeyRing`（`CDN_SIGN_KEY_REF` 经 KMS 解出、新旧并存 10 分钟）；依赖：f3 任务 1.3（`KmsEnvelope`）；验证：L0 轮换后 5 分钟旧 URL 通过、11 分钟失败
  - KMS 配置契约验证解封及错误引用拒绝。单对象与 Web 前缀在轮换后 5 分钟接受旧签名，满 10 分钟拒绝。旧 Web 链接在 11 分钟时仍未到自身 `exp`，验签继续拒绝。新链接始终用当前密钥，重试不会延长宽限期。
- [x] 3.4 提交 `docs/contracts/fixtures/cdn-sign-vectors.json`（≥ 10 组单对象与前缀向量）并在 `docs/` 运维手册说明边缘函数校验算法；验证：L0 测试读取向量文件全部匹配
  - 独立生成 10 组单对象和 10 组前缀向量，Rust 签发结果和全部 60 条校验记录匹配。部署文档记录边缘校验顺序。
- [x] 3.5 把 f3 清单的 `packageUrl` 与 Web `webBaseUrl` 接入 `CdnSigner`；依赖：f3 任务 11.5、本组 3.1–3.3；验证：MF-12、MF-17 在 CDN 模式下通过，未配置 CDN 时原生包链接回落预签名
  - 真实 API 进程用文件 KMS 解封配置的密文并签发可验证的包链接。合同测试验证 Web 前缀及相对资源路径验签、24 小时签名期限、原生清单省略 Web 字段。包链接经过分钟对齐及到期校验。源站回落实测读包通过。部署边缘按已交付签名向量独立验收。

## 4. 分片上传会话与配额计量（第 11–12 周，BE2）
- [x] 4.1 实现 `UploadSessionRepository`；依赖：f2 任务 6.6；验证：CT-34 `upload_session_repository_postgres_contract_test` 含 RLS 共有用例与状态迁移通过
  - 在 PostgreSQL 的 `mp_file_app` 角色下验证创建、读取、无租户读写限制、跨租户隔离、三种终态和并发竞争。SQL 捕获确认每个仓储方法显式绑定租户。缺片完成请求的 1603 验收在 4.3 跟踪。
- [x] 4.2 实现 `UploadSessionService::create`（分片 5–64 MiB 默认 8 MiB、按用途上限、24h、每分片 1h 预签名 URL）；验证：L1 分片过小 1001、包 101 MB 1601、20 MiB 得 3 个 URL 三个用例通过
  - 受限 PostgreSQL 角色下验证输入拒绝与会话、存储归属持久化。20 MiB 包返回三条一小时 PUT 链接，全部可通过签名传输入口上传。签名失败及 PostgreSQL 拒绝插入会话时清理临时上传。本地后端可从同一存储卷恢复和合并分片。
- [x] 4.3 实现 `complete`（分片齐全、大小一致、sha256 校验、已 completed 幂等、非 open 1001 `session_not_open`）与 `abort`；验证：L2 缺分片 1603 且仍 open、sha256 不符删除对象、重复完成不重复累加三个用例通过
  - PG17 验证缺片或大小不符时保持开放、SHA-256 不符删除合并对象、业务回滚后可重试以及两条连接并发完成只计量一次。取消与完成共用行锁，已有对象和其他应用会话受保护。代理及直连 S3 两页协议契约与本地重传回执契约通过。
- [x] 4.4 实现 `upload_session_reaper` worker（过期 → expired + 中止底层分片，每批 ≤ 1000）；依赖：f2 任务 10.1–10.4；验证：L2 可推进时钟 24h+1min 后会话 expired 且 MinIO 无未完成分片上传
- [x] 4.5 实现 `FileQuota::{reserve, release}` 原子计量（0 行 → 3700 并删对象）；验证：CT-25 新增并发用例（剩余 10 MB、5 × 4 MB 并发恰好 2 成功）通过
  - PG17 受限角色验证两次完成、三次 3700 及对象清理。业务回调返回 3700 时回滚已执行的写入。文件删除和配额返还在同一租户事务提交，其他应用的计数保持原值。

## 5. 缓存（第 12 周，BE2）
- [x] 5.1 `REDIS_URL` 必填校验与 standalone / sentinel / cluster 模式选择沿用上游 `RedisMode`；验证：L2 缺 `REDIS_URL` 启动失败、启动时 Redis 不可达仍 ready（degraded）两用例通过
  - 启用 Redis 时校验 URL 和模式。真实 API 进程与原生 Redis 的三种部署模式均通过断线和恢复验证，状态从 `degraded` 转为 `ok`，两次均返回 HTTP 200。
- [x] 5.2 包装层实现逻辑键 `mp:` → `REDIS_KEY_PREFIX` 替换、非 `mp:` 键拒绝、无 TTL 写入拒绝，并把上游直接 `redis::cmd` 调用点迁到包装层；验证：L0 前缀与拒绝用例通过，`cargo deny`/自定义 lint 断言 `mp-infra` 外无 `redis` 依赖
  - 搜索与限流使用缓存接口。已有 IM 状态通过基础设施接口保留旧地址与生命周期。工作区 Redis SDK 直接依赖由 CI 通过 Cargo 元数据检查。
- [x] 5.3 实现租户作用域访问器 `TenantCache::for_tenant(ctx)`（键 `mp:{tenant}:{domain}:…`）；验证：L0 租户 A 无法构造 `mp:B:` 键的用例通过
  - 租户 UUID 取自请求上下文，完整键和空段在发送命令前被拒绝。真实 Redis 验证同一资源 ID 的两个租户各自读写，并检查实际键前缀与过期时间。
- [x] 5.4 读写失败回落与 `mp_cache_errors_total{op}` 指标；验证：L2 Redis 断开时读取发布快照类数据成功且计数增加
  - 真实 Redis 断连时，冷读返回 PostgreSQL 的最新值并记录一次 `op="get"`。Redis 在已确认未命中、PostgreSQL 查询仍进行时断开，也能返回数据库快照并记录一次 `op="set"`。
- [x] 5.5 三模式契约测试 `tests/contract/cache.rs`（依赖：f2 任务 4.3）（GET / SET EX / SET NX EX / DEL / EXPIRE / INCR / PUBLISH-SUBSCRIBE / 无永久键巡检）；验证：`test-env.sh run -- cargo test --features redis-cache --test cache_contract_test` 三模式全绿
  - `test-env.sh run` 的原生 Redis 7.4、8.12 两轮各通过三拓扑契约，覆盖全部 cluster 主节点和跨节点发布订阅。2026-12-05 使用本机 Docker Redis 7.4.12 复验，standalone、sentinel、cluster 各一项通过，无忽略或筛除。 [容器回执](../../../docs/gates/evidence/f4-cache-redis-docker-20261205/receipt.json)

## 6. 消息总线（第 12 周，BE2）
- [x] 6.1 `MQ_BACKEND` 选择与 `mq-nats` 校验接入 `adapters::validate`，NATS 不可达就绪 degraded；验证：L2 未编译 `mq-nats` 配置 nats 启动失败
  - 真实 API 在未编译 `mq-nats` 时以 2 退出并指明缺失特性，默认 Basu 报告 `ok`。启用 NATS 后，同一 API 进程在离线、恢复、断连和重连时通过 `checks.mq` 报告对应状态，HTTP 始终为 200。
- [x] 6.2 依赖 f2 任务 4.3，把上游 `mq/tests.rs`、`mq_integration_test` 改写为工厂化 `tests/contract/mq.rs`（主题、单发 / 批量、订阅顺序、消费组单消费者、ack / nack、健康检查、basu 跨进程不可见）；验证：`--features mq-nats` 下 basu 与 nats 容器全绿
  - 2026-12-05 本机 Docker NATS 2.15.3 启用 JetStream 后，Basu、Core NATS 和 JetStream 的共用契约 10 项通过，含两种 JetStream 订阅的拒绝重投递和 Basu 双进程隔离。无跳过。 [本机验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-05-f4-nats-docker.md)
- [x] 6.3 发送重试按配置指数退避并计数 `mp_mq_send_failures_total{backend}`；验证：L1 NATS 停机、`max_retries=3` 共尝试 4 次并计数 1
  - 实际 NATS 连接断开后验证三次附加尝试、15/30/40 ms 配置间隔和一次最终失败计数。批量发送独立计数一次，同一客户端重连成功后计数保持不变。此用例已随 6.2 的本机 Docker 容器复验通过。
- [x] 6.4 在 `docs/` 架构说明中写明"总线只承载可丢失通知，业务事件走 outbox"并列出当前总线主题；验证：L2 `should_project_search_after_crash_before_bus_delivery` 通过且文档链接检查通过
  - 完成（2026-12-06）。真实发布 API 提交后被强制终止，独立 worker 从 PostgreSQL 恢复原待处理行并投影。Typesense 和 Meilisearch 各通过崩溃恢复及发布下架合同，架构文档已核对持久队列边界、平台主题和 IM 的 `updates.events` 路由，相关链接检查通过。 [本机验收](../../../docs/handoff/TASK-SNAPSHOT-2026-12-06-f4-search-after-api-crash.md)

## 7. 审计（第 12–13 周，BE2）
- [x] 7.1 为 db / file / quickwit 三实现补全 `AuditLogger::health_check` 并接入 `checks.audit`；依赖：f2 任务 13.1（审计不可用启动失败）；验证：L2 撤销审计写权限后启动非零退出、运行中审计库不可写时 `/ready` 503
  - PG17 受限应用角色验证真实服务进程在撤销 `INSERT` 后非零退出。运行中的 HTTP 契约验证表或序列授权撤销时 503，恢复后 200。文件不可追加及 Quickwit 集群 HTTP 故障也返回 503。
- [x] 7.2 提供同事务写入 API `audit.write_in(conn, entry)` 并校验按类必填字段（AUTH / ADMIN / STATE / SECRET）；验证：L1 业务回滚无审计行、STATE 缺 `reason` 写入被拒两个用例通过
  - PG17 以受限应用角色写入并读回四类记录。业务约束失败会回滚审计行，STATE 缺少 `reason` 或数据库拒绝审计追加会回滚业务写入。
- [x] 7.3 接入脱敏：字段名规则 + 令牌前缀（`mpat_` 等 9 个）→ `[REDACTED]`；依赖：f2 任务 13.2；验证：CT-27 新增审计路径哨兵用例通过
  - CT-27 验证九类令牌、敏感字段、嵌套对象与数组、令牌型字段名及 PEM。PG17 读回两种数据库写入路径，Quickwit 检查实际使用的 NDJSON 编码。
- [x] 7.4 在 `roles.sql` 中把 `mp_audit_app` 对 `audit_log` 限定为 `INSERT, SELECT`；依赖：f2 任务 6.9；验证：CT-20 `audit_repository_postgres_contract_test` 断言 UPDATE / DELETE 权限错误、未设租户 0 行
  - PG17 验证父表追加、租户隔离、未设租户零行、更新删除被拒。现有和 worker 新建的子分区均撤销直接应用与只读授权，既有默认授权可随迁移清理。
- [x] 7.5 `AUDIT_BACKEND=file|quickwit` 异步镜像与失败计数 `mp_audit_mirror_failures_total{backend}`；验证：L2 Quickwit 不可达时业务成功、DB 有行、计数增加
  - 迁移 0026 与同事务入口已实现持久化入队。PG17 验证提交和回滚、租户隔离、队列只保存源行坐标，以及普通任务 runner 跳过镜像队列。
  - 后台 worker 已接入角色调度。PG17 与 HTTP 契约验证 Quickwit 503 或拒收后计数增加、保存退避并恢复投递，文件 JSONL 与源行一致。原生 Quickwit 0.8.1 验证建索引和检索读回。
  - 服务默认以 PostgreSQL 为权威。真实服务进程在 Quickwit 连接被拒时仍返回 `/ready` 200。受限 API 和 worker 登录验证两种写入入口各提交一行，失败计数增加两次，镜像任务保留且可重试。
- [x] 7.6 为 CT-20 补充分区与归档用例：预建未来 3 个月分区、超保留期整月导出 Parquet 到 `mp-exports/archive/audit/`、对象存储不可用时不 drop；依赖：f2 任务 11.4（`partition_maintainer` 实现导出与 drop）；验证：CT-20 新增两例通过
  - PG17 与原生 MinIO 验证 1,002 行跨页全量读回、当月及未来三个月分区、断线告警与恢复、导出后迟到追加保护。真实 worker 进程领取租约并完成归档；迁移 0027 升级、回退和再升级通过。

## 8. 搜索：引擎、outbox 与索引 worker（第 11 周，BE1）
- [x] 8.1 `SEARCH_ENGINE` 选择接入 `adapters::validate`，`SearchEngineAdapter` 增补 `swap_alias` / `get_alias`（Typesense alias、Meilisearch `swapIndexes`）；验证：L1 两引擎别名切换用例通过
  - 启动选择和就绪检查已接入。真实启动进程验证非法选择、缺少 feature 和连接设置错误。搜索引擎不可达时报告 degraded。
  - Typesense 原生别名和 Meilisearch 指针交换通过同一套真实引擎契约。覆盖稳定名读写与查询、切换、保留旧物理索引、重复发布和缺失目标保护。
- [x] 8.2 实现 `IndexSchema`（miniapps / versions / orgs、多语言字段 `name_{l}` 与分词配置、facet / sort 字段）与物理名 / 别名命名；验证：L0 命名用例与 L1 建索引用例通过
  - 三类索引生成稳定别名和按代物理名。Typesense 27.1 与 Meilisearch 1.12.8 原生实例各创建三类索引，读回过滤、排序和中英日语言设置。两项既有搜索集成测试及 PG17 搜索 outbox 契约通过。
- [x] 8.3 实现 `SearchOutboxWriter::enqueue`（同事务、`generation_seq`、空 payload）；依赖：f2 任务 6.6、11.1；验证：CT-23 `search_outbox_postgres_contract_test` 含回滚无行与 generation 单调
  - PG17 以 `mp_miniapp_app` 验证三种逻辑索引和跨租户全局序列。业务约束回滚后无 outbox 行；提交的四条写入保留操作类型，payload 均为 SQL `NULL`。
- [x] 8.4 实现 `DocBuilder`（PG 行 → `MiniAppDoc`/`VersionDoc`/`OrgDoc`，tombstoned 转 Delete，描述截断 2000 字符、文档 ≤ 64 KB）；验证：L0 截断与转换用例通过
  - L0 验证三类文档与删除意图、Unicode 截断，以及 JSON 65,536 / 65,537 字节边界。PG17 读取实际迁移表及关联字段并构建三类文档。批量读取、权限接线和索引写入跟踪在 8.5。
- [x] 8.5 实现 `search_indexer` worker（租约、批 500、同批归并、防旧覆盖、墓碑写 Redis、attempts ≥ 10 死信、引擎不可达整批退避、推进 watermark）；依赖：f2 任务 10.1–10.4；验证：L2 同批归并只删一次、旧代不覆盖、引擎停机 attempts 仍 0 三用例通过
  - 迁移 0023 已实现按租户和文档键读取三类投影。PG17 以 `mp_search_worker` 验证 500 键上限、租户隔离及源表读取权限。后续接入持租约的批处理和投递。
  - 两种原生引擎已支持幂等文档批写与删除。Typesense 检查逐项导入回执，Meilisearch 等待任务落地。读取失败区分连接断开和文档缺失。
  - worker 已注册到服务的后台角色。PG17、Redis 7.4、Typesense 27.1、Meilisearch 1.12.8 端到端验证同批只删一次、旧代不覆盖、24 小时墓碑防回灌、100 条断线积压 attempts 保持 0 并恢复、死信指标及成功水位。
- [x] 8.6 本地 compose 增加 `search` profile（Typesense），并在 `docs/` 开发手册写明启动命令；验证：`docker compose --profile search up -d` 后 `search_engine_contract_test` 连接成功
  - profile、默认和自定义端口、持久卷及开发命令已落地，Typesense 27.1 原生单引擎 6 项契约通过。Docker Desktop 返回 `unable to start`，容器启动验收待补。
  - 2026-12-05 已用 `search` profile 启动 ARM64 Typesense 27.1。实际 Rust 适配器通过回环端口运行配置与就绪契约，1 项通过。 [容器回执](../../../docs/gates/evidence/f4-search-compose-20261205/receipt.json)

## 9. 搜索：重建、过滤安全、多语言与兜底（第 11–12 周，BE1）
- [x] 9.1 实现 `search_rebuild` worker 与 CLI `mp-server index rebuild --tenant --index`（递增 `rebuild_generation`、水位 W、全量扫描、墓碑跳过、追平、原子切别名、二次追平、旧索引 24h、失败回滚、Redis 不可用拒绝重建）；验证：SA-04 与 L2 重建中持续写入（新增 50、删除 10）用例通过
  - SA-04 的请求契约验证受限角色并发提交产生连续四代，索引和租户各自计数，现有水位与最近成功时间保留。实际 CLI 使用租户引用提交并输出 job ID，未知租户或索引被拒绝。
  - PostgreSQL 重建输入已通过验收。迁移 0024 提供仅对 search worker 开放的源键扫描。水位与回放契约包含序列低 ID 晚提交、已投递记录、租户与索引隔离以及分页边界。
  - 未发布代构建已通过原生验收。扫描期间旧别名继续查询及投递。Typesense 暂存代追平 50 条新增和 10 条删除，导入失败清理暂存代。Meilisearch 验证已确认删除、清除中断残留、保护已发布代及 Redis 断线拒绝启动。
  - 运行时重建 worker 已接入。迁移 0025 保存切换及回滚记录、应用代和旧代保留期。原生契约覆盖 50 新增和 10 删除后的发布、二次追平、失败回滚、回执丢失和 24 小时到期清理。
- [x] 9.2 实现 `FilterBuilder`（租户首条、`AllowedField` 枚举、值正则）包裹上游 `filter_safety`，`SearchRequest.filters` 收为 crate 内可见；验证：SA-02 与 L0 注入值被拒用例通过
  - Typesense 和 Meilisearch 的共享契约验证租户首条、单值与集合过滤、跨租户隔离以及 1001。关键词和向量边界只接受类型化过滤，混合查询合并两分支的租户范围。
- [x] 9.3 接入多语言检测（`whatlang`）与 locale 后缀映射；验证：L1 日文检索命中 `name_ja` 用例通过
  - 两个原生引擎验证省略语言时“天気”只命中 `name_ja` 的文档，显式中文使用 `name_zh`，纯数字使用租户默认字段。与投影 schema 共享 locale 后缀。
- [x] 9.4 实现 `pg_trgm` 兜底查询（租户内 ILIKE + similarity、转义 `%` `_` `\`、`limit ≤ 20`、`fallback=true`），分发面调用返回 3500 / 3501 不回落；依赖：f2 任务 6.4；验证：SA-03 与通配符转义用例通过
  - 默认构建与双引擎构建的 SA-03 在 PG17 受限角色下通过。控制台保留已绑定的租户和过滤条件，分发查询在关闭、断线时分别返回 3500、3501；两个原生引擎验证健康分发查询通过租户别名翻页。
- [x] 9.5 两引擎共用契约测试 `tests/contract/search_engine.rs`（建索引、别名、upsert、delete、过滤、语言字段、generation、健康）；验证：`--features search-typesense,search-meilisearch` 两引擎容器全绿
  - `tests/contract/search_engine.rs` 由两种真实适配器工厂共用。原生 Typesense 27.1 和 Meilisearch 1.12.8 通过 12 项合同，含建索引、别名、写删、租户过滤、多语言、健康，以及经过 PG17 outbox、Redis 和 worker 的旧代保护。两引擎容器夹具和 Rust CI 已接线，Docker Desktop 无法启动且远端 Rust 工作流手动禁用，容器验收待执行。
  - 2026-12-05 在同一轮本地 Docker 运行中连接 Typesense 27.1、Meilisearch 1.12.8、PostgreSQL 17 和 Redis 7。共享与引擎专属契约共 12 项通过，无失败、无忽略。 [双引擎回执](../../../docs/gates/evidence/f4-search-compose-20261205/receipt.json)

## 10. 分析：outbox 与 flusher（第 11 周，BE1）
- [ ] 10.1 第 11 周前 2 天尝试取回 UakWeb `duckdb_impl.rs` / `clickhouse_impl.rs`，在 PR 中记录取回结果与取舍（取回 / 重写）；验证：PR 描述含来源说明，`docs/adr/` 新增或更新 D4 落地记录
  - 2026-11-24 本机上游目录不可用，仓库各引用的历史无原实现。暂按 D-7 重写，记录见 ADR-0009，PR 来源说明待补。
- [x] 10.2 先写 `analytics_backend_parity_contract_test`（SA-05）与 fixture 事件集（跨日、跨宿主、跨版本、重复设备、7 天保留边界），此时为红；验证：测试编译通过且因实现缺失而失败（`todo!()` 桩）
  - 同一测试目标先后在 `query DuckDB active devices` 和 `query ClickHouse active devices` 桩运行失败。两后端分别执行同一份 fixture，包含 7 天和 8 天边界事件。
- [x] 10.3 扩展 `AnalyticsWriter`（`write_batch_idempotent`、`health`）与 `AnalyticsReader`（五个新查询）、分析事件目录新变体和 `noop` 实现；验证：`cargo check -p mp-server` 默认 feature 通过
  - 业务事件用 `NormalizedAnalyticsEvent` 建模，保留旧 `AnalyticsEvent.user_id()` 接口。双后端走统一 traits，实库验证兼容批写、六指标对照和登录载荷脱敏。闭合事件目录和 Noop 分别测试。
- [x] 10.4 实现 `AnalyticsOutboxWriter`（同事务、`dedup_key` `ON CONFLICT DO NOTHING`）；依赖：f2 任务 6.6；验证：CT-24 `analytics_outbox_postgres_contract_test` 含重复 `dedup_key` 一行用例
  - 复用 `PostgresOutboxWriter` 入口。PG17 验证跨事务与并发去重、回滚释放键、跨租户独立、空键和历史行前滚。0021 迁移合同检查 RLS 与可逆性。
- [x] 10.5 实现 `analytics_flusher` worker（全局租约、批 1000、毒消息计数、`none` 直接标记、失败退避 1–60s、flush 后 7 天保留清理）；依赖：f2 任务 10.1–10.4；验证：L2 毒消息与后端停机积压追平两用例通过（以 noop / 故障注入后端）
  - 与 outbox 清理联动，有界删除过期且无对应 outbox 行的 `analytics_outbox_key`。仍有待 flush 或 retained outbox 行时保留键。
  - PostgreSQL 17 实测 5000 行故障后追平、毒消息、60 秒退避、租约栅栏、行锁跳过及保留清理。服务进程已注册 worker，并通过角色调度合同。DuckDB 和带鉴权的 ClickHouse 均实测从 PostgreSQL flush；ClickHouse 故障只降级 readiness，DuckDB 已接入日常保留维护。
- [x] 10.6 `ANALYTICS_BACKEND` 接入 `adapters::validate`，DuckDB 在 `MP_ROLE ≠ all` 时启动失败；验证：L2 `MP_ROLE=api` + duckdb 启动失败
  - 编译两个分析 feature 时启动 `mp-server serve`，`api` 加 DuckDB 退出 2 并报告 `MP_ROLE=all` 约束。默认构建另验证缺少所选 feature 的报错。

## 11. 分析：DuckDB 实现（第 12 周，BE1）
- [x] 11.1 实现 DuckDB DDL（`events`、`_meta`、`ix_events_tenant_ts`）与写连接 / 只读连接分离；验证：L1 建表幂等与只读连接写入被拒用例通过
  - 2026-11-24 用锁定 DuckDB 2.0.0 本机验证，分析模块 13 例通过，含重开、只读事务与建表失败回滚。
  - D-9 静态构建包含 JSON 扩展，链接检查与双后端 20 项严格契约通过。已验证旧动态库创建的 `events.duckdb` 能由静态构建读写，并由旧动态库读回。
- [x] 11.2 实现 `write_batch_idempotent`（Appender 批量 + 同事务更新 `last_flush_id`、区间跳过）；验证：L2 写后标记前崩溃重放事件数不变
  - 本机 DuckDB 实库覆盖提交后重开、同批重放、区间重叠、较小 ID 迟到及水位写失败回滚。PostgreSQL flusher 联调跟踪 10.5。
- [x] 11.3 实现六个查询（dau、mau、launches、update_funnel、version_distribution、retention）与租户过滤、窗口上限 1001；验证：SA-05 中 DuckDB 部分对 fixture 期望值通过
  - DuckDB 2.0.0 以相同 fixture 通过六项指标、跨租户/宿主/应用隔离、日期范围和第 1001 个分组拒绝。带 PG17 的 `mp-server --lib` 345 项通过。
- [x] 11.4 实现每日按租户保留期删除与每周 `CHECKPOINT`；验证：L1 7 天保留套餐事件 8 天后不可见
  - DuckDB 实库验证 7 天界线、逐租户日频、跨重启周频检查点与过期重放。SA-05 对照 ClickHouse 实际 TTL 合并后的查询；定期调用接入 10.5。

## 12. 分析：ClickHouse 实现（第 12–13 周，BE1）
- [x] 12.1 实现 ClickHouse DDL 双模板（单节点 `MergeTree` / 集群 `ReplicatedMergeTree ON CLUSTER`，按月分区、`tenant_id` 首排序键、`retention_days` 列级 TTL、两个物化视图、`mp_flush_log`）；验证：L1 两模板渲染结果列定义一致、单节点容器建表成功
  - 2026-11-24 两模板渲染通过，本机隔离 ClickHouse 26.12.1.363 两次建表成功，实测 TTL 定义和两张物化视图。单节点容器验收待补。
  - 2026-12-05 直接复用仓库的 DDL 渲染函数，两项模板用例通过。ARM64 ClickHouse 24.10.2.80 通过本机 Compose 鉴权连接和两轮建表，实查四个对象、分区、排序键、TTL 和初次写入的视图结果。 [容器回执](../../../docs/gates/evidence/f4-clickhouse-compose-schema-20261205/receipt.json)
- [x] 12.2 实现 `write_batch_idempotent`（`insert_deduplication_token`、`mp_flush_log` 区间跳过）；验证：L2 同一区间写两次结果不变
  - 单节点实库验证同批重放、迟到 ID、水位写失败后重开并重放不同范围；明细和两类物化视图计数均符合预期。
- [x] 12.3 实现六个查询（读物化视图与明细）与租户过滤；验证：SA-05 中 ClickHouse 部分对 fixture 期望值通过
  - 本机 ClickHouse 26.12.1.363 与 DuckDB 2.0.0 六项逐项相等，验证同设备跨日期和租户、当前视图与历史明细合并，以及历史过期事件不可见。
- [x] 12.4 本地 compose 增加 `analytics` profile（ClickHouse 28123 / 29009）并更新部署文档；验证：`docker compose --profile analytics up -d` 后契约测试连接成功
  - profile、端口绑定、挂载和健康检查通过 `docker compose config` 检查。相同账号配置在本机独立 ClickHouse 启用鉴权并通过 5 项契约。Docker Engine 请求超时，待 24 容器连接验证。
  - 2026-12-05 实际启动 `analytics` profile 的 ClickHouse 24 容器，回环鉴权与建表通过。Rust 客户端的完整 HTTP 契约仍需在此容器上执行。 [本机验收](../../../docs/handoff/TASK-SNAPSHOT-2026-11-24-f4-analytics.md#2026-12-05-clickhouse-24-容器)
  - 2026-12-05 使用该 profile 启动独立的 ARM64 ClickHouse 24.10.2.80。Rust 客户端通过鉴权 HTTP 连接，建表和批次重放两项契约均通过，无忽略。重开后水位为 30，启动视图为 7 次，活跃设备视图为 1 台。 [Rust 容器回执](../../../docs/gates/evidence/f4-clickhouse-compose-rust-20261205/receipt.json)

## 13. 分析：双后端契约与隐私验收（第 13 周，BE1）
- [ ] 13.1 运行 SA-05：同一 fixture 在 DuckDB 与 ClickHouse 六指标逐行相等、`dedup_key` 去重一致；验证：CI job `analytics-parity` 绿
  - `analytics-parity` 已接入 Rust workflow，使用 `analytics` compose profile 和一次性 PG17 执行 20 项严格契约。本机原生实库测试通过，远端 Rust workflow 当前被禁用，容器与 CI 运行仍待验收。
  - 2026-12-05 在本机 Docker 复跑同一作业的六个测试目标，修复受限探针登录缺少 Casbin 启动角色的问题后，22 项均通过。双后端六项查询逐项相等，PG17 出箱去重通过。远端 CI 回执仍待验收。 [本机双后端回执](../../../docs/gates/evidence/f4-analytics-parity-compose-20261205/receipt.json)
- [x] 13.2 哨兵隐私测试：以 `MP_SENTINEL_` 宿主用户 id 与设备 id 走完 outbox → flusher → 两后端，全表扫描无哨兵；验证：L2 `should_not_store_identifiers_in_analytics` 通过
  - 跨事务重复投递只保留两条 outbox 事件。PG17 实测原始哨兵进入 outbox，lease worker 确认两条，DuckDB 2.0.0 和 ClickHouse 26.12.1.363 实库读回两条及预期哈希，逐表全列扫描无哨兵。
- [ ] 13.3 `--all-features` 编译与 clippy 通过，移除 `testing/strategy.md` 中"analytics-* 允许失败"的 CI 豁免；依赖：f1 任务 2.6（CI 编译矩阵）；验证：CI `cargo check -p mp-server --all-features` 与 `clippy -D warnings` 绿
  - Rust 1.96 本地全目标编译与全 feature 严格 Clippy 通过。`test-features (all)` 现执行两项检查，分析作业使用严格脚本。Rust workflow 当前被禁用，远端验收待完成。

## 14. G4 闸口：全部适配器过契约测试（第 14 周，BE1、BE2）
- [ ] 14.1 汇总运行存储、缓存（三模式）、消息总线（两后端）、审计（CT-20）、搜索（两引擎、CT-23、SA-01 – SA-04）、分析（CT-24、SA-05）、上传会话（CT-34、CT-25）契约测试；验证：CI 任务 `g4-adapters` 全绿并归档报告
  - `g4-adapters` 已汇总五个契约作业，在作业摘要和构建产物记录提交与各组状态。搜索新增 CT-23、SA-02 至 SA-04 目标，存储、审计和上传会话共用 PG17 与 MinIO 夹具。SA-01 发布与下架全链路及远端报告回执仍待验收。
- [ ] 14.2 F 退出标准第 1 条验收：默认、`im`、`scylla-backend,redis-cache,mq-nats,search-typesense,otel`、`search-*`、`analytics-*`、`--all-features` 六种组合编译通过；依赖：f2 任务 14.2、f5 任务 1.5（`im` 组合）；验证：CI 编译矩阵全绿
  - 2026-11-25 在 Rust 1.96 上按 `test-features` 参数执行 `cargo check --locked -p mp-server --all-targets`。六组本机编译通过，既有搜索与组合适配器测试仍有告警。远端 Rust workflow 处于手动禁用状态，CI 矩阵回执待补。
- [ ] 14.3 降级演练：依次停 Redis、搜索引擎、ClickHouse、Quickwit，核对 `nfr/slo-capacity-limits.md` §5 对应行为与 `/ready` 输出；验证：演练记录附在 PR，含各依赖停机时的指标截图与响应样例
  - 1.3 已验证 Redis、双搜索引擎和 ClickHouse 的真实进程就绪响应。Quickwit 0.8.1 真实传输故障下 PostgreSQL 审计提交成功，失败计数增加 1，持久化任务按退避重试。恢复后 Quickwit 查到同一条审计记录且队列清空。分析查询的历史快照降级与 PR 中的截图和响应样例仍待验收。
  - 2026-12-05 使用 Compose ClickHouse 24 复验同一 API 进程的离线启动、恢复、已建立连接断线及重连，就绪 HTTP 状态均为 200。独立 flusher 合同验证分析积压指标从 3,601 秒恢复至 0 秒。 [分析积压回执](../../../docs/gates/evidence/f2-analytics-flush-lag-20261205/receipt.json)
  - 2026-12-06 同一正式 API 进程对 Docker Redis 的连接切断后，清单和已验签的 `launch.check` 分别首次读取故障后新增的 PostgreSQL 发布，继续返回 200 并签发启动票据。就绪状态 `ready → degraded → ready`，三阶段 HTTP 均为 200。验签请求的 Redis 重放检查跳过计数为 `0 → 1 → 1`。分发合同 8 项通过。 [分发断连回执](../../../docs/gates/evidence/f4-local-distribution-redis-outage-20261206/receipt.json)
