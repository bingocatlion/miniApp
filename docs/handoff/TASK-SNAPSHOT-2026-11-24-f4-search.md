# f4 搜索任务快照

任务 8.3 提供 `SearchOutboxWriter::enqueue`。`TenantTx::run_outbox` 将写入绑定到调用方的业务事务与租户。小程序、版本和组织使用同一 PostgreSQL 序列，worker 通过文档引用读取最新业务状态。接入示例见 [搜索服务设计](../detailed-design/services/mp-search.md)。

RED 在真实 PG17 与 `mp_miniapp_app` 角色下运行到 enqueue 实现桩。GREEN 先分配 generation 41，再由业务唯一约束错误回滚，outbox 无该行。之后跨两个租户提交 generation 42–45，包含同一小程序的 Upsert 和 Delete，四条 payload 均为 SQL `NULL`。

PG17 严格执行 CT-23、CT-24、通用 outbox writer 和 relay 共 10 项，全部通过。旧 generation 过滤与合并同一文档的 Upsert、Delete 跟踪在 8.5。

任务 8.2 已完成。`IndexKind` 统一 outbox 中的逻辑名称、租户别名和物理名。小程序、版本、组织共享租户和代字段。小程序的中、英、日名称和描述按语言配置分词，同一语言的地区变体共用字段。

RED 中命名和 schema 测试触发实现桩。启用 schema 后，真实 Typesense 27.1 拒绝未索引的租户 facet，真实 Meilisearch 1.12.8 返回的设置缺少 `name_ja`。GREEN 中两个 loopback 原生引擎各成功建立三类索引并读回字段设置。命名单测、两项原生契约、两项原搜索集成测试和 PG17 CT-23 均通过。两个搜索 feature 的严格 Clippy 和无默认 feature 编译均通过。 [BF-20261124-14](../bugfix/BugFix-20261124-search-schema-adapters.md)

任务 8.4 已完成。`DocBuilder` 使用带租户标识的 PostgreSQL 行构建小程序、版本及组织文档。小程序和组织的 tombstone 转为删除，已 tombstoned 的父小程序也使版本转为删除。字段选择与建索引使用同一语言后缀规则。同一语言按配置中的 locale 次序选取翻译。

RED 中两类构建测试触发显式桩，tombstone 错走 locale 校验，65,537 字节的不可裁剪文档被接受。GREEN 验证默认及本地化描述的 2,000 字符限制和 65,536 字节 JSON 上限，按本地化描述、默认描述的顺序裁剪，剩余字段超限时返回 `DocumentTooLarge`。PG17 从迁移后的表读回三类行，覆盖稳定版本、已批准宿主、`daily_snapshot` 启动量、可空提交时间与组织联接。

最终双搜索 feature 的库测试 367 项、PG17 合同 2 项和原生建索引合同 2 项通过。严格 Clippy 与无默认 feature 的库编译通过。索引 worker 的租约批读与投递继续跟踪在 8.5。

任务 8.5 的 PostgreSQL 批读阶段已实现。迁移 0023 为 `mp_search_worker` 提供小程序、版本、组织的受限投影读取。三个入口按租户和文档 UUID 共同匹配，每批最多 500 对键。小程序和翻译来自同一 SQL 快照，启动量统计最近 30 个已结束的 UTC 日。

RED 在 PG17 中运行到 worker 读实现桩。GREEN 以实际 worker 角色读回三类投影，验证重复键合并、错租户无结果、禁止直接读取源表、500 键接受、501 键和长度不一致拒绝。迁移契约验证入口、内部函数及源表的授权边界，并验证回滚删除函数。双搜索 feature 的库测试 367 项、PG17 搜索契约 3 项、迁移契约 18 项及严格 Clippy 通过。8.5 的租约批处理、引擎投递、墓碑与重试仍待实现。

任务 8.1 的引擎选择和就绪检查阶段已实现。启动按 `SEARCH_ENGINE` 校验编译 feature，使用现有引擎配置，允许以 `SEARCH_URL`、`SEARCH_API_KEY` 覆盖。未知选择原先继续读取 i18n 并以 101 退出，现在在依赖初始化前以 2 拒绝。关闭显示 `disabled`，引擎断线返回 HTTP 200 并标记搜索为 `degraded`。真实 Typesense 27.1 与 Meilisearch 1.12.8 分别报告 `ok`。

双搜索 feature 的 367 项库测试、17 项启动、就绪及原生引擎契约通过。默认构建的 6 项启动测试、无默认 feature 的库编译和双搜索 feature 严格 Clippy 通过。8.1 的别名切换继续跟踪。 [BF-20261124-15](../bugfix/BugFix-20261124-search-startup-selection.md)

任务 8.1 的 Typesense 别名阶段已完成。RED 触发别名查询实现桩。GREEN 在真实 Typesense 27.1 上以稳定别名读写旧代，切换新代后校验新文档和旧物理索引，重复切换保持当前目标，缺失的目标被拒绝。双搜索 feature 的 367 项库测试、6 项原生引擎契约和严格 Clippy 通过。Meilisearch 的别名切换继续跟踪。

任务 8.1 已完成。Meilisearch 的 RED 返回 `UnsupportedFeature`。GREEN 以真实 Meilisearch 1.12.8 验证指针交换、稳定名读写和查询、旧物理索引保留、重复切换和缺失目标保护。两个引擎共用这套契约。双搜索 feature 的 367 项库测试、7 项原生引擎契约、2 项过滤安全契约及严格 Clippy 通过。

任务 8.5 的引擎投递阶段已完成。RED 在原生 Typesense 27.1 上重放批次时收到 409。GREEN 在两个引擎上确认批量 upsert 和重复删除。Typesense 的部分导入失败保留错误语义且不回传文档字段。两种适配器的断线读取均返回连接错误。367 项库测试、10 项搜索引擎契约、2 项过滤安全契约和严格 Clippy 通过。租约调度、墓碑、死信和水位接入继续跟踪。 [BF-20261124-16](../bugfix/BugFix-20261124-search-document-batches.md)

任务 8.5 的 PostgreSQL 队列阶段已完成。RED 触发租约批处理桩。GREEN 以实际 `mp_search_worker` 运行三项队列契约，验证失效租约拒绝投递、跳过被锁行、单批最多 500 行、断线批次延迟且 attempts 保持 0、重试到期后确认、单行指数退避、第 10 次死信与按成功行推进水位。367 项库测试、6 项 PostgreSQL 搜索契约及严格 Clippy 通过。还需将文档归并、generation 防旧覆盖、Redis 墓碑和死信指标接入索引 worker。

任务 8.5 已完成。RED 在真实 PG17、Redis 7.4 和 Typesense 27.1 上触发 worker 投递桩。GREEN 的四项 worker 契约覆盖 Typesense 原生请求只删一次、Meilisearch 原生任务确认、旧代保护、Redis 24 小时墓碑、100 条积压断线 attempts 不增加并全部恢复，以及 `/metrics` 的死信计数。故障恢复场景还验证物理索引已创建但别名尚未发布时的重放。368 项库测试、19 项搜索和指标契约及双引擎严格 Clippy 通过。

任务 8.6 的配置阶段已完成。Compose RED 找不到 Typesense 服务。GREEN 验证默认配置排除 Typesense，启用 `search` 后使用 27.1 镜像、仅绑定 `127.0.0.1:28108` 并挂载数据卷，端口覆盖有效。共享 Cargo 契约在只编译 Typesense 时通过 6 项，在原生双引擎上通过 8 项。隔离 Compose 项目的实际启动返回 `Docker Desktop is unable to start`，8.6 保留容器验收项。

2026-11-25 完成任务 9.2。两次 RED 分别触发单值和集合过滤的实现桩。GREEN 验证过滤条件只能由已验证租户构造，完整表达式限 2,048 字节。SA-02 在原生 Typesense 27.1 和 Meilisearch 1.12.8 上验证同类文档的租户隔离、指定集合和 1001。混合查询的两条分支共享范围，冲突范围在查询前拒绝。373 项库测试、36 项搜索契约与严格 Clippy 通过。[BF-20261125-01](../bugfix/BugFix-20261125-search-tenant-filter.md)

2026-11-25 完成任务 9.3。RED 确认锁定的 whatlang 将“天気”识别成 `cmn`。GREEN 确认两种原生引擎在省略语言时只命中 `name_ja`，显式中文命中 `name_zh`，纯数字回退租户默认字段。查询与建索引复用同一 locale 后缀。376 项库测试、31 项搜索与 PG17 投影契约及双引擎严格 Clippy 通过。[BF-20261125-02](../bugfix/BugFix-20261125-search-japanese-field-selection.md)

2026-11-25 完成任务 9.4。RED 触发查询入口的实现桩。后续断言暴露 Typesense 页码固定为 1、PG 时间戳序列化为字符串、分发关闭时先校验参数三处差异。GREEN 在 PG17 受限角色下验证关闭和断线时的控制台回退、租户与组织隔离、宿主等过滤、三个字面通配符、相关度排序及单页 20 条上限。分发关闭返回 3500，断线返回 3501，两个原生引擎通过各自租户别名返回不同的两页。默认 355 项与双引擎 417 项通过。业务 HTTP 路由由 MVP2 接入。 [BF-20261125-03](../bugfix/BugFix-20261125-typesense-keyword-pagination.md)

2026-11-25 完成任务 9.1 的重建请求阶段。RED 的四次并发请求均触发持久化实现桩。GREEN 用 PG17 的 `mp_search_app` 同时提交四次请求，获得连续的第 1–4 代。第二个索引独立从第 1 代开始，已有租户从第 3 代递增到第 4 代并保留水位 17 与原成功时间。未知租户返回未找到，状态表保留三行。默认库测试与两个搜索契约共 356 项通过。CLI 与重建 worker 后续接入。

2026-11-25 完成任务 9.1 的重建输入阶段。两项 RED 分别触发源键扫描与水位实现桩。GREEN 在 PG17 的 `mp_search_worker` 角色下分页读取三类源键，验证最新 generation、同代删除优先及对历史非标准 UUID 大小写的兼容。低 ID 事务未提交时水位查询立即拒绝，提交后可重放该行与已投递的高 ID 行。501 条记录分为 500 和 1 两页。迁移 0024 的权限及上下行可逆性通过。双搜索 feature 的 385 项测试、原生 Typesense、Meilisearch 和 Redis 的 15 项回归、19 项核心迁移契约及严格 Clippy 通过。`ignore-check` 仍报告 81 条 SDK 既有条目，已按上一提交逐行核对。CLI、引擎重建编排和持续写入验收继续跟踪。

2026-11-25 完成任务 9.1 的未发布代构建阶段。RED 先触发构建实现桩，之后原生删除契约在 Typesense 的缺失索引断言处失败。GREEN 用 PG17、Redis 7.4 和 Typesense 27.1 暂停新索引导入，验证旧别名仍可查询，并通过常规索引 worker 写入 50 条新增和 10 条删除。恢复导入后，新索引追平这 60 条已投递记录和 Redis 墓碑。注入导入失败后新索引被清除。Meilisearch 1.12.8 验证删除确认、重试清除中断残留、保护已发布代和 Redis 断线时拒绝新建。404 项回归及双引擎严格 Clippy 通过。别名切换与二次追平的租约编排、失败状态持久化、旧代保留及 CLI 待完成。 [BF-20261125-04](../bugfix/BugFix-20261125-search-index-deletion-receipt.md)

2026-11-25 完成任务 9.1 的切换与保留阶段。迁移 0025 引入切换和回滚记录及旧代保留表。原生 Typesense 验证切换后的别名查询包含同期新增的 50 条并排除删除的 10 条。在暂停切换期间提交的写入由第二次重放补齐。分别注入切换和回滚回执丢失，验证按已确认的远端别名续跑。Meilisearch 验证跨轮恢复和连续发布两代。测试核对 24 小时保留期限并模拟到期，worker 确认当前别名指向更新的代再删除旧代。核心迁移 20 项和原生 worker 11 项通过。 [BF-20261125-05](../bugfix/BugFix-20261125-search-alias-uncertain-receipt.md)

2026-11-25 完成任务 9.1 的 CLI 阶段，任务 9.1 已验收。RED 的实际进程返回 `unrecognized subcommand 'index'`。GREEN 以非 owner 登录角色运行 `mp-server index rebuild --tenant --index`，核对指定租户和索引的 job ID、递增与未知输入拒绝。默认构建 357 项测试、双搜索 feature 409 项测试、20 项迁移契约、严格 Clippy、迁移锁和 OpenSpec 校验通过。

2026-11-25 完成 9.5 的双引擎 CI 接线阶段。RED 在启用 Meilisearch 后仍读到缺失端点，随后复现清理按名字选择容器。GREEN 的脚本命令契约验证 Meilisearch v1.12.8 与 Typesense 以随机 loopback 端口启动并导出，选项关闭时跳过 Meilisearch，按标签和容器 ID 清理，保持子命令退出码 23。Compose 静态配置、工作流 YAML、Bash 语法和 OpenSpec 校验通过。本机 Docker socket 仍报告 Desktop 无法启动，9.5 实际容器验收继续跟踪。 [BF-20261125-27](../bugfix/BugFix-20261125-search-fixture-cleanup.md)

2026-11-25 完成 9.5 的共享契约实现与原生验证。精简构建的 RED 在就绪校验收到 `MissingFeature { key: "STORAGE_BACKEND", feature: "s3-storage" }`。测试显式选择本地存储后，GREEN 在 Typesense 27.1、Meilisearch 1.12.8、PG17 与 Redis 上通过 12 项搜索引擎契约、11 项索引 worker 契约、两项过滤及两项启动契约，服务库 445 项通过。两引擎走同一个工厂测试体，验证建索引、别名切换、写删、租户过滤、语言、健康和旧代保护。仅启用 Typesense 且未提供 Meilisearch 环境变量时，独立入口六项通过。严格 Clippy、格式和 OpenSpec 校验通过。Docker Desktop 无法启动且远端 Rust 工作流手动禁用，8.6 和 9.5 的容器验收仍待实跑。F4 已验收 48/63。 [BF-20261125-28](../bugfix/BugFix-20261125-search-contract-readiness.md)

## 2026-12-05 搜索容器验收

F4 8.6 与 9.5 已通过。Typesense 27.1 使用本机 Compose 的 `search` profile 启动，Rust 配置与就绪合同验证回环连接。随后加入容器化的 Meilisearch 1.12.8、PostgreSQL 17 和 Redis 7，在同一 Rust 测试程序下完成 12 项双引擎契约，零失败、零忽略。范围包括建索引、别名、文档写删、租户过滤、多语言、旧代保护和探针。测试后清理了本轮的独立容器和卷。 [容器回执](../gates/evidence/f4-search-compose-20261205/receipt.json)
