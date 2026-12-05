# 发布与下架后端详细设计

## Context

`mp_release` 已有发布槽、全局版本号序列、永久保留的分区事件表和宿主绑定。`mp-server` 中的 `release_snapshot`、`SnapshotReader` 和分发搜索读取这些状态。`mp-contract` 已声明六条开发者路由，创建、放量与回滚已有入参 DTO，响应及两个上下架入参仍为通用 JSON。发布写侧需要接入现有的组织授权、幂等和 outbox。

主要依据见 [发布服务设计](../../../docs/detailed-design/services/mp-release.md)、[状态机](../../../docs/detailed-design/db/state-machines.md)、[接口目录](../../../docs/detailed-design/api/catalog.md)和[租户存储配额](../../../docs/detailed-design/services/mp-saas.md#4-配额)。

## Goals / Non-Goals

- 发布状态按租户和应用隔离，写入通过一个 PostgreSQL 事务边界，分发和索引沿既有读路径得到同一结果。
- 通过六条接口支撑开发者控制台 D1.9，使用本地 Docker 完成 SA-01。管理端强制上下架和宿主绑定审批沿各自业务入口演进。

## Decisions

### 请求边界和接口契约

路由沿用开发者 catalog、开发者会话、`X-Request-Id`（UUID v7 幂等键）和标准信封。参考 `dev_app_metadata` 的 handle → repository 链路，在数据库中核对租户、归属组织、成员有效状态和角色。查询要求 Viewer 及以上，写操作要求 Owner 或 Admin。按 `rel` 放量时先解析租户内发布引用取得应用 ID，再在应用锁下核对两者关系与授权。测试同时覆盖跨租户、同租户跨组织和观察者写入。

| 方法 | 入参 | 成功数据 |
|---|---|---|
| `dev.releases.create` | `version_ref`、`ratio`、`note?`、`expected_revision` | 发布记录和提交后的应用修订 |
| `dev.releases.list` | 路径 `app`，可选历史游标 | 发布记录与 `release_event` 时间线，各自有界，按 `(created_at,id)` 倒序 |
| `dev.releases.rollout` | 路径 `rel`，`ratio` | 更新后的发布记录和应用修订 |
| `dev.releases.rollback` | `to_version_ref?` | 新的稳定发布记录和应用修订 |
| `dev.apps.delist`、`dev.apps.relist` | `reason` | 本次 listing、应用修订和发布事件引用 |

应用和版本复用既有公开 ID，发布新增 `mp_rel_` 引用以供列表和放量往返使用。两条上下架都要求去除首尾空白后非空的原因，依据公共 API 目录和 D1.9，覆盖服务设计表格中省略 `relist` 入参的简写。下架原因写入 `listing_reason`，上架清除当前下架原因，两次操作的原因均留在事件和审计。列表投影控制台需要的数据。沿用 catalog 路径和幂等头，生成 Rust 与 TypeScript SDK 所需的请求和响应契约。

### 事务、门禁与写入顺序

共享写事务以 `miniapp FOR UPDATE` 起步，随后锁有关 `miniapp_version`、`release` 并读取绑定，遵守审核路径锁序。在同一事务中比较应用修订、决定状态、保存幂等结果及业务副作用。复用 `idempotency::tx` 和租户 outbox 事务能力，避免跨事务重放。每个实际状态变化递增应用修订，更新的版本行维护各自修订。发布槽以 `ux_release_slot` 为约束，写入新槽或晋升前先退出现有冲突槽。数据库序列只在创建和回滚时取值，事务回滚造成的序列间隔可接受。

- **批准和运行状态**。创建要求目标属于同一应用且为 `approved`，放量要求活动候选和 `gray`。读取当前应用、租户、组织及批准的 host binding，验证能力与 scopes 的子集关系、可选最低 Dimina 版本的 semver。一次响应附完整 `details.gates`，其中 `host_binding` 失败优先返回 3003，其余门禁失败 3300。
- **包完整性**。通过 `ObjectKey::stored_package` 校验租户和应用前缀，读取归属该应用的 `package_artifact` 并核对对象字节数及 SHA-256。对象存储先查元数据大小，再用有界流核对实际字节和摘要，上限 100 MiB。当前上传流程未给 S3 摘要元数据建立可信来源，所以两种存储均复核实际对象。对象缺失、范围非法、超限或摘要不符均使 `package_integrity` 失败。将有截止时间的对象 I/O 放在应用锁之前，使用事务内锁定的制品引用、键、大小和摘要复核预检证据，只有相同制品仍有效时才接受，避免长时间持锁和跨版本误用。
- **配额**。优先沿用 `mp_saas.quota_usage(quota='storage_bytes', period='1970-01-01')` 的累计计量口径，按显式套餐或内置默认套餐将 `storage_quota_gb` 换算成字节。仓库没有该累计行的生产写入路径，历史租户缺少台账且已存对象时，按租户以 `package_artifact.size_bytes` 和开放文件已提交用量计算实际持久化字节。用迁移或域内受控读能力限制跨域列访问并覆盖空台账、真实占用和超限。发布校验存量，上传和文件完成仍是配额预留的归属点。无有效套餐及用量无法读取时拒绝发布。

### 槽变化、事件与快照

新灰度保留稳定槽，可按相同或更高比例替换候选。全量创建替换两个旧槽，并只将 `unlisted` 转为 `listed`。放量比例相等返回当前结果，增量使用同一候选记录，100% 晋升复用原候选号。回滚默认有候选时回到当前稳定包，否则选择最近被替换的历史稳定包，显式目标须属于当前应用且为 `superseded` 或 `online`。回滚复核包完整性、上架允许条件和运行状态，铸造高于当前稳定与候选号的新号。撤灰度时旧稳定槽先退出，新稳定行可指向同一个原版本。开发者下架保留活动槽，活动版本转 `offline`，从 `delisted` 上架时依槽恢复 `online` 或 `gray`。

| 实际状态变化 | 发布事件 | 索引 | 分析 | Webhook | 通知 |
|---|---|---|---|---|---|
| 创建灰度或全量 | `create` 或 `full` | 应用 upsert | `ReleaseCreated` | `release.published` | 组织成员 |
| 放量 | `rollout`，晋升时 `full` | 晋升时应用 upsert | `ReleaseRollout` | 晋升时 `release.published` | — |
| 回滚 | `rollback` | 应用 upsert | `ReleaseRolledBack` | `release.rolled_back` | 组织成员和租户管理员 |
| 下架或上架 | `delist` 或 `relist` | 应用 upsert | `ListingChanged` | `app.listing_changed` | 组织 Owner 和 Admin |

每次变化保存审计。搜索通过 `SearchOutboxWriter` 分配数据库 generation 并传递应用文档引用，消费者按 PostgreSQL 当前状态重建投影。分析使用稳定事件去重键，Webhook 和通知复用现有出站通道及资格校验。提交后调用已有的 `SnapshotReader::invalidate`，通过 Redis 和本地驱逐传播，链路失败按现有指标和 TTL 收敛。幂等重放以及相同比例的放量无新增业务副作用。

### 本地验收拓扑

用独立的 PostgreSQL、Redis、Typesense 和 Meilisearch 本地 Docker 测试实例复用现有双引擎 fixture。可预置有效组织成员、租户计划、宿主签名密钥、已批准版本和实际包对象。通过真实 HTTP 调用 `dev.releases.create`，确认事务输出，运行原生索引消费者并等待该 outbox 行处理完成，再调用签名的 `dist.search`。通过 `dev.apps.delist` 更新 listing，检查下架后索引更新前的 PostgreSQL 可见性保护和消费者推进后的投影。响应验证应用稳定标识及当次 `version_code`，回执记录 HTTP、数据库事务、outbox generation 和引擎结果。发布和下架必须由业务接口驱动。

## Risks / Trade-offs

- 分发快照与索引异步更新。提交后及时驱逐快照，终端搜索再以 PostgreSQL 当前可见性过滤，双引擎验收同时覆盖两条路径。
- 同一应用的发布、审核和上下架并发。统一应用锁和固定锁序，依赖活动槽唯一约束、幂等响应及回滚测试，包括并发提交同一修订。
- 文件对象或现存台账状态不完整。先支持当前可用对象后端和历史落库数据，测试大小、摘要、跨租户键、缺省套餐和存量超额，失败响应以门禁返回。

## Migration Plan

沿用既有槽、序列及发布事件表。新增权限或受控跨域查询时，补充可逆迁移与 RLS 合约测试，在路由切换前完成本地 up/down/up 验证。先部署写侧再开放控制台接入，回滚时撤回路由或服务版本，保留已提交的发布、审计和 outbox，继续由既有读侧消费。
