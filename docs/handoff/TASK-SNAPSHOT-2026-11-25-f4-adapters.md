# F4 适配器配置任务快照

2026-11-25 完成 1.1。RED 中环境变量未进入统一选择器，高层旧配置也未覆盖低层新配置。GREEN 验证六类环境变量、默认和环境文件、本地覆盖、扁平环境变量与 `APP__*` 的优先级，以及现有存储、搜索、分析和审计调用方读取到同一个选择。默认构建的库测试和配置、搜索及分析启动契约共 362 项通过。存储、缓存、消息总线和审计的 feature 校验继续在 1.2 跟踪。

2026-11-25 完成 1.2。RED 中 `--no-default-features` 进程接收 `direct_s3` 后直到 i18n 初始化才失败。GREEN 验证 `direct_s3` 与 `proxy_s3` 在依赖初始化前以 2 退出并指明 `s3-storage`。未知配置值、Redis 与 NATS feature 缺失也按相同方式报告。默认构建 365 项、无默认 feature 构建 5 项和启用 Redis 与 NATS feature 的配置契约 4 项通过。 [BF-20261125-06](../bugfix/BugFix-20261125-storage-startup-feature-gate.md)

2026-11-25 完成 2.3。RED 中真实 MinIO 的连接关闭后，`exists` 仍返回 `Ok(false)`。GREEN 用隔离 MinIO 验证 proxy S3 和 direct S3 在 `.probe` 不存在时返回 200，断线后返回 503 且存储检查为 `down`。默认库测试、就绪和存储共 373 项通过。该证据计入 1.3 的存储部分。 [BF-20261125-07](../bugfix/BugFix-20261125-minio-readiness-not-found.md)

2026-11-25 完成 7.1。RED 中数据库审计只有读取权限时仍返回 200，且服务未按预期退出。GREEN 以 PG17 受限应用账号验证启动拒绝、运行中的表和序列授权丢失返回 503 及恢复后返回 200。文件路径不可追加和本机 Quickwit HTTP 协议故障也返回 503。默认库、审计、就绪、启动和存储共 380 项通过。该证据计入 1.3 的审计部分。 [BF-20261125-08](../bugfix/BugFix-20261125-audit-readiness-append-permission.md)

2026-11-25 完成 7.4。RED 查到四个审计子分区有直接授权。GREEN 撤销现有分区及未来分区的直接访问路径，保留父表的租户内追加和读取。CT-20 审计访问、启动、分区维护、系统租户事务、迁移锁及 PG17 迁移 RLS 契约共 13 项通过。 [BF-20261125-09](../bugfix/BugFix-20261125-audit-partition-access.md)

2026-11-25 完成 7.2。RED 分别触发事务写入桩与 STATE 必填字段桩。GREEN 用 PG17 受限角色验证 AUTH、ADMIN、STATE、SECRET 的列映射，业务冲突回滚审计，校验失败或追加被拒回滚业务。`mp-server` 默认套件 1,060 项通过，两项按现有定义忽略。库与两个审计测试目标通过严格 Clippy。

2026-11-25 完成 7.3。CT-27 的 RED 确认文件保存了虚构令牌，扩展用例还发现令牌可以出现在字段名内。GREEN 验证文件单条和批量、两条 PostgreSQL 写入路径及 Quickwit 的 NDJSON 编码。默认 `mp-server` 与 `mp-observability` 套件共 1,086 项通过，两项按现有定义忽略。清理关停测试的重复 lint 注解后，两个 crate 的 `--all-targets` 严格 Clippy 通过。 [BF-20261125-10](../bugfix/BugFix-20261125-audit-credential-redaction.md)

2026-11-25 完成 7.5 的事务入队阶段。RED 触发入队未实现桩，并复现普通任务 runner 领取镜像任务。GREEN 验证 PG17 同事务提交及回滚、源行租户边界、普通任务与镜像任务分开消费，以及迁移 0026 升级、回退、再升级。默认 `mp-server` 套件 1,067 项通过，两项按现有定义忽略。严格 Clippy、迁移哈希锁及 expand-only 校验通过。运行时镜像投递、失败计数与断线恢复仍在 7.5 跟踪。

2026-11-25 完成 7.5 的后台投递阶段。PG17 与 Quickwit 协议故障测试验证 503 和 HTTP 200 拒收保持审计行及待投递任务，记录失败后按持久化时间退避，恢复后清理任务。文件 JSONL 与源行一致。隔离的原生 Quickwit 0.8.1 完成建索引、投递和检索，审计时间按实际时刻比对。镜像契约六项通过，默认 `mp-server` 套件 1,069 项通过。服务入口将 PostgreSQL 设为权威写入继续在 7.5 跟踪。

2026-11-25 完成 7.5 的服务接线。RED 中 `AUDIT_BACKEND` 选择镜像后仍未开启审计。GREEN 验证真实进程在 Quickwit 连接被拒时 `/ready` 返回 200。PG17 受限 API 与 worker 登录验证兼容日志和同事务写入均提交到 PostgreSQL，两条镜像失败计数和退避分别落地。默认 `mp-server` 套件 1,072 项通过，三项使用原有或隔离环境配置忽略，其中原生 Quickwit 契约已单独执行。无默认特性的配置与就绪用例十项通过。严格 Clippy、OpenSpec 和迁移哈希锁校验通过。 [BF-20261125-11](../bugfix/BugFix-20261125-audit-mirror-authority.md)

2026-11-25 完成 7.6。RED 在真实 PG17 和 MinIO 上到达未实现的 Parquet 归档入口。GREEN 核对 1,002 行跨页完整读回，确认当月与未来三个月预建、MinIO 断线时保留分区并触发告警、恢复后重试、迟到追加阻止删除。真实 `MP_ROLE=worker` 进程使用受限登录领取租约并写入归档回执。默认套件首轮 1,075 项通过，三项按既有配置忽略。最终归档、分区、就绪及告警契约共 16 项通过，迁移 0027 升级、回退、再升级及 Prometheus 告警校验通过。默认特性的全目标严格 Clippy 通过。F4 进度 30/63。 [BF-20261125-12](../bugfix/BugFix-20261125-audit-archive-completeness.md)

2026-11-25 完成 2.1 的缺失对象阶段。RED 在原生 MinIO 上复现 proxy S3 和 direct S3 下载缺失对象时返回通用服务错误。GREEN 在本地、代理和直连上验证幂等删除、存在性、五种读取路径的 `NotFound`，保留就绪契约对连接断开的判定。默认 `mp-server` 套件 1,078 项通过，三项按既有配置忽略。正常读写、范围边界、分片与预签名继续在 2.1 跟踪。 [BF-20261125-13](../bugfix/BugFix-20261125-s3-missing-object-error.md)

2026-11-25 完成 2.1 的流式读写与范围阶段。RED 在本地触发倒序范围下溢，在 MinIO 代理和直连复现响应结束位置超过实际长度。GREEN 三后端核对 1 MiB 流式上传、完整与流式读回、大小和元数据，以及范围截断和无效输入。默认 `mp-server` 套件 1,081 项通过，三项按既有配置忽略。 [BF-20261125-14](../bugfix/BugFix-20261125-storage-range-bounds.md)

2026-11-25 完成 2.1 的分片生命周期阶段。RED 在原生 MinIO 上复现两个 S3 模式在上传完成后查询分片返回通用错误。GREEN 用相同契约验证本地、代理和直连的乱序分片上传、分片列表、合并内容、已结束上传的错误类别、重复取消和取消后对象缺失。默认 `mp-server` 套件 1,084 项通过、三项按既有配置忽略。存储契约与旧集成目标的严格 Clippy 通过。2.1 的预签名仍在跟踪。 [BF-20261125-15](../bugfix/BugFix-20261125-s3-multipart-lifecycle.md)

2026-11-25 完成 2.1 的直连 S3 预签名契约。原生 MinIO 接受签名的 PUT、GET 和分片 PUT，逐字节验证读回并核对分片 ETag 后完成合并。默认 `mp-server` 套件 1,085 项通过，三项按既有配置忽略。共享契约通过严格 Clippy。本地与代理 S3 继续在 2.1 跟踪。

2026-11-25 完成 2.1。本地与代理 S3 的 RED 触发缺失的应用签名传输入口。真实 HTTP 在本地与两种 MinIO 模式核对上传、下载、分片 ETag 和合并内容，并验证应用链接的方法、过期、大小限制及浏览器 ETag 可见性。真实 API 进程修正旧 scope 的路由顺序后，用 PG17 受限登录完成本地签名 PUT、GET 和 no-store 检查。默认套件 1,088 项通过、三项按既有配置忽略。三后端共享契约 13 项通过。无默认特性构建的本地契约 5 项通过。全目标严格 Clippy 和 OpenSpec 校验通过。本机 Docker daemon 返回 503，改用原生 PG17 与 MinIO 执行同一测试目标。F4 进度 31/63。 [BF-20261125-16](../bugfix/BugFix-20261125-storage-transfer-route-order.md)
