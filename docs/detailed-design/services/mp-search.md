# mp-search 小程序搜索与索引投影

> 权威级别：服务端模块设计（第 4 级）。表 `db/schema.md` §11（`mp_search.search_outbox`、`index_state`）；接口 `api/catalog.md` `dist.search`、`dev.search`、`tenant.search`、`admin.search.indexes.*`；错误码 3500/3501；决策 D5（Typesense 默认）。架构 §O、§F（搜索层隔离）、§N。来源：[搬: `crates/backend/src/search/{traits.rs,models.rs,config.rs,client.rs,typesense_impl.rs,meilisearch_impl.rs,filter_safety.rs,multilingual/,embedding/}`]，索引 worker / 文档模型 / 查询构建 [新]。

## 1. 职责

把 PostgreSQL 中的小程序、版本、开发者组织投影到搜索引擎；为终端（分发面）与三个控制台提供搜索；引擎关闭时控制台走 PG 兜底。搜索索引不是真相源，可随时从 PG 重建（架构 §M）。

## 2. 模块树

```text
mp-search/src/
  engine/          [搬: search/{traits.rs, models.rs, config.rs, client.rs, typesense_impl.rs, meilisearch_impl.rs, error.rs}]
  multilingual/    [搬: search/multilingual/{detector.rs, tokenizer.rs}]
  embedding/       [搬: search/embedding/{traits.rs, local.rs, openai.rs}]（feature search-embedding-openai）
  filter_safety.rs [搬: search/filter_safety.rs] + [新] FilterBuilder（§7.2）
  schema.rs        [新] 三类索引的 IndexSchema（§4）
  docs.rs          [新] PG 行 → 文档构造（DocBuilder）
  outbox.rs        [新] SearchOutboxWriter（供其他域同事务写入）
  indexer.rs       [新] search_indexer worker（§5）
  rebuild.rs       [新] 重建流程（§6）
  query.rs         [新] DistSearch / ConsoleSearch（§7）
  fallback.rs      [新] PG ILIKE + pg_trgm 兜底（§8）
  api/{dist,dev,tenant,admin}.rs
```

`SearchEngineAdapter` 保留索引、文档和查询接口，并提供 `get_alias` 与 `swap_alias`。

## 3. 索引命名

| 索引 | 名称 | 用途 |
|---|---|---|
| 小程序 | `{prefix}miniapps_{tenant_uuid_nodash}_g{generation}` | 终端搜索 + 控制台 |
| 版本 | `{prefix}versions_{tenant}_g{n}` | 控制台 |
| 组织 | `{prefix}orgs_{tenant}_g{n}` | 租户 / 运营控制台（架构 §O 称 `developers_{tenant_id}`，本设计统一为 `orgs_` 与 catalog `type=orgs` 一致） |

- `prefix` = `SEARCH_INDEX_PREFIX`（默认 `mp_{env}_`），隔离多环境共用集群。
- 读写一律通过**别名** `{prefix}miniapps_{tenant}`（Typesense collection alias；Meilisearch 用 `swapIndexes`）指向当前 generation；重建时切别名（§6）。
- 平台跨租户检索（运营面）：逐租户并发查询（上限 16 并发）并合并（按 `_text_match` 降序），不建全局索引；租户 > 200 时运营搜索退化为 PG 兜底。

Typesense 使用原生 collection alias。新物理索引确认存在后，`swap_alias` 发布目标，后续经稳定别名的读写由 Typesense 路由。`get_alias` 返回目标物理名，别名不存在时返回 `None`。相同目标可以重复发布，缺失的目标返回错误。 [Typesense Collection Alias](https://typesense.org/docs/27.1/api/collection-alias.html)

Meilisearch 在每个租户别名的 `{alias}_mp_alias` 索引中保存当前物理名。切换时先写入临时索引，再以 `swapIndexes` 原子发布指针。适配器按指针路由文档读写和查询，两个文档索引保留原物理名。交换完成后清理临时索引。交换结果未知时保留临时索引，等待确认。引擎 API key 需要覆盖该别名的元数据索引，并具备创建、文档读写、交换、查询任务和清理索引的权限。 [Meilisearch 索引交换](https://www.meilisearch.com/blog/zero-downtime-index-deployment)

```rust
let alias = kind.alias(prefix, tenant_id);
let target = kind.physical_name(prefix, tenant_id, generation);
engine.swap_alias(&alias, &target).await?;
let published = engine.get_alias(&alias).await?;
```

## 4. 文档模型

```rust
#[derive(Serialize)]
pub struct MiniAppDoc {
    pub id: String,                 // miniapp uuid
    pub tenant_id: String,          // 冗余，过滤兜底
    pub app_id: String, pub app_alias: Option<String>,
    pub org_id: String,
    pub name: String,               // 默认语言名
    #[serde(flatten)] pub names: BTreeMap<String, String>,         // name_zh / name_en / name_ja …
    #[serde(flatten)] pub descriptions: BTreeMap<String, String>,  // description_zh …
    pub category: String, pub tags: Vec<String>,
    pub host_app_ids: Vec<String>,  // approved 绑定
    pub listing: String,            // unlisted|listed|delisted|tenant_offline|platform_offline
    pub state: String,
    pub version_name: Option<String>, pub version_code: Option<i64>,
    pub launch_30d: i64,            // 来自 daily_snapshot 汇总，日更
    pub rating: Option<f32>,        // 预留
    pub updated_at: i64,            // unix 秒
    pub generation: i64,            // 写入时的 outbox generation，用于防旧覆盖
    #[serde(skip_serializing_if = "Option::is_none")] pub embedding: Option<Vec<f32>>, // 企业版 vector
}
```

语言字段：`locale` → 后缀映射 `zh-CN→zh`、`en-US→en`、`ja-JP→ja`（`platform_settings.locales` 新增语言时映射表追加并触发 `update_index`）。schema：`name_*` / `description_*` 为 `string` + 对应语言 tokenizer（`FieldMultilingualConfig` [搬: `models.rs:69`]）；`host_app_ids`、`listing`、`category`、`state`、`org_id` 为 facet / filter 字段；`launch_30d`、`updated_at` 为 sort 字段。

`VersionDoc{id, tenant_id, miniapp_id, app_id, app_name, version_name, state, submitted_by, submitted_at, updated_at, generation}`；`OrgDoc{id, tenant_id, org_ref, name, state, owner_name, company, updated_at, generation}`。

`IndexKind` 同时用于 outbox 逻辑索引名、稳定别名和物理索引名。`projection_schema` 根据租户和 generation 生成三种投影的字段配置。小程序的地区变体按语言合并，例如 `en-US` 与 `en-GB` 共用 `name_en`、`description_en`。

```rust
use mp_server::search::schema::projection_schema;
use mp_server::search_index::IndexKind;

let kind = IndexKind::MiniApps;
let alias = kind.alias("mp_dev_", tenant_id);
let locales = ["zh-CN", "en-US", "ja-JP"].map(str::to_owned);
let schema = projection_schema(kind, "mp_dev_", tenant_id, 0, &locales)?;
engine.create_index(&schema).await?;
```

Typesense 的字段索引覆盖全文搜索、过滤和排序，语言使用字段的 `locale`。Meilisearch 使用独立的设置任务应用 searchable、filterable、sortable 和 `localizedAttributes`，建索引接口会等到创建与设置均成功。 [Typesense 字段配置](https://typesense.org/docs/27.1/api/collections.html) · [Meilisearch 语言设置](https://www.meilisearch.com/blog/meilisearch-1-10)

建索引契约使用两个隔离服务。在环境中配置 `MP_TEST_TYPESENSE_URL`、`MP_TEST_TYPESENSE_API_KEY`、`MP_TEST_MEILISEARCH_URL`、`MP_TEST_MEILISEARCH_API_KEY`。测试只接受 `127.0.0.1` 端点。

```bash
scripts/test/run-cargo-test-strict.sh --label search-projection -- \
  cargo test --locked -p mp-server --features search-typesense,search-meilisearch \
  --test search_engine_contract_test
```

`DocBuilder` 将 `MiniAppRow`、`VersionRow` 和 `OrgRow` 变成可写入适配器的 `DocumentChange`。读取方提供带租户范围的行以及稳定版、已批准宿主和近 30 天启动数等查询结果。时间字段以 Unix 秒输出，generation 取当前 outbox。小程序或组织的 tombstone 生成删除意图，父小程序的 tombstone 也使版本投影生成删除意图。

小程序翻译按配置中 locale 的次序选择。同一语言使用第一个有翻译的地区版本，其名称和描述来自同一行。默认和本地化描述先限制为 2,000 个 Unicode 字符。序列化后的 JSON 超过 65,536 字节时，先缩减本地化描述，再缩减默认描述。如果剩余字段仍超限，返回 `DocumentTooLarge`。

```rust
use mp_server::search::document::{DocBuilder, DocumentChange};

let change = DocBuilder::miniapp(row, &translations, &locales, outbox_generation)?;
match change {
    DocumentChange::Upsert { document, .. } => {
        engine.add_documents(&alias, vec![document]).await?;
    }
    DocumentChange::Delete { id } => engine.delete_documents(&alias, vec![id.to_string()]).await?,
}
```

## 5. Outbox 与索引 worker

其他域在业务事务内通过 `mp_server::outbox::search::SearchOutboxWriter` 提交投影意图。`TenantTx::run_outbox` 将写入能力绑定到调用方的 PostgreSQL 连接和当前租户。

```rust
use mp_server::outbox::{
    search::{IndexKind, SearchOp, SearchOutboxWriter},
    PostgresOutboxWriter,
};
use mp_server::repository::diesel_impl::TenantTx;

TenantTx::run_outbox(conn, tenant_id, |tx| {
    PostgresOutboxWriter.enqueue(tx, IndexKind::MiniApps, miniapp_id, SearchOp::Upsert)
})?;
```

插入时以 `nextval('mp_search.generation_seq')` 分配全局单调的 `generation`（schema §11）。序列允许事务回滚留下间隔。`payload` 为 SQL `NULL`，worker 根据文档 ID 和租户读取最新 PostgreSQL 状态。

`search_indexer` worker（`mp-server.md` §8 租约，批 500）：

1. `SELECT … FROM search_outbox WHERE processed_at IS NULL AND next_attempt_at <= now() ORDER BY id LIMIT 500 FOR UPDATE SKIP LOCKED`。
2. 按 `(tenant_id, index, doc_id)` 归并。最大 generation 决定本次操作，相同 generation 时 Delete 优先。已被更高代取代的记录无需再投递。
3. 对 Upsert，在 `WorkerCtx::tx` 的租约事务中，以 `mp_search_worker` 批量读取当前 PostgreSQL 行并构造文档。写入的 `doc.generation` 来自 outbox。源行缺失或已进入 `tombstoned` 状态时转为 Delete。
4. 写前在稳定别名读取引擎文档和 Redis 墓碑。引擎里的 generation 大于等于本次时跳过，更高代墓碑也会阻止本次写入。首次收到某租户索引的任务时，创建并发布该索引的 generation 0。
5. 删除前写入 Redis `mp:search:tomb:{alias}:{doc_id} = generation`，TTL 为 24 小时。Lua 比较完整十进制 generation，防止重放降低墓碑代号。删除未完成时，相同 generation 的重试会继续删除旧文档。
6. `add_documents`（upsert 模式）按索引分组批量提交；成功 → `processed_at=now`；失败 → `attempts += 1`，`attempts ≥ SEARCH_MAX_ATTEMPTS(10)` 时置 `processed_at=now` 并告警；死信判定为 `processed_at IS NOT NULL AND attempts ≥ 10`（成功行的 attempts 必 < 10，无需 `dead` 列）；引擎不可达 → 整批不标记，退避。
7. 按租户和索引推进 `index_state.watermark` 与 `last_ok_at`。水位只取成功行的最大 ID，且单调递增。失败行保留各自的处理状态。

迁移 0023 将投影读取权限授予 `mp_search_worker`。每次读取最多传入 500 对租户和文档 UUID，按两者同时匹配，重复键只返回一行。数据库函数仅返回索引所需字段。小程序和翻译在同一 SQL 快照中读取，`launch_30d` 统计最近 30 个已结束的 UTC 日。

```rust
use mp_server::search::projection::{self, ProjectionKey};

// conn is the PostgreSQL connection in the fenced search worker transaction.
let sources = projection::miniapps(conn, &[ProjectionKey {
    tenant_id,
    doc_id: miniapp_id,
}])?;
```

`projection::versions` 和 `projection::orgs` 接受相同的键结构。

适配器的 `add_documents` 按完整文档 upsert，返回已确认的文档 ID。Typesense 一次发送 JSONL 并逐行检查结果，HTTP 200 中的失败行仍返回错误。Meilisearch 批量写入和删除均确认引擎任务完成。重复执行同一批 upsert 或删除会收敛到相同结果。引擎连接失败和文档不存在返回不同错误，供 worker 选择后续处理。 [Typesense Documents](https://typesense.org/docs/27.1/api/documents.html)

`queue::process_due` 通过 `WorkerCtx::tx_blocking` 在同一租约事务中选取到期行、执行投递回调和保存结果。回调按选取顺序交回每行的处置，或声明整个引擎不可用。不可用批次从尝试结束起延迟 30 秒，保留 attempts 和水位。单条失败按 1 秒起步、最高 60 秒的指数间隔重试，第 10 次标记为死信。成功行在同一事务中推进对应索引水位。

```rust
let report = process_due(ctx, Utc::now, move |conn, rows| {
    dispatch(conn, rows)
}).await?;
```

`SEARCH_ENGINE` 选中引擎且 `MP_ROLE` 含 `worker` 或 `all` 时，服务会注册 `search_indexer`。worker 经 `REDIS_URL` 连接墓碑存储，默认 `redis://127.0.0.1:6379`。单轮引擎与 Redis 调用限时 18 秒。Redis 或搜索引擎不可用时，整批按同一方式延迟。事务提交后将新增死信计入 `mp_search_dead_total`。

投递与重建使用 `mp-infra` 的同一缓存连接。逻辑墓碑键 `mp:search:tomb:{alias}:{doc_id}` 按 `REDIS_KEY_PREFIX` 转换，默认以 `mp:{RUN_MODE}:` 开头。墓碑原子保留最大代号并带 24 小时 TTL。已有 worker 在使用旧物理键 `mp:search:tomb:…` 的环境升级时，可将 `REDIS_KEY_PREFIX` 设为 `mp:` 继续读取原有墓碑。更换前缀时，先将仍有效的墓碑及剩余 TTL 迁到新前缀，再切换该环境的投递与重建进程。

`launch_30d` 日更：`daily_snapshot` worker 结束后为每租户写一条 `op=Upsert, doc_id=*` 的批量刷新任务（worker 识别 `*` 为"刷新该租户全部 listed 文档的 launch_30d 字段"，用 Typesense `update` partial）。

## 6. 重建（带水位）

CLI `mp-server index rebuild --tenant <ref> --index miniapps` 负责提出重建请求，运营 HTTP 入口由 MVP2 接入。请求使用 `index_state.rebuild_generation` 记录进度。首次为已有租户创建状态时返回第 1 代，之后原子递增并保留已有水位和最近成功时间。CLI 的 job ID 格式为 `{tenant_ref}:{index}:{rebuild_generation}`。

从运营环境运行以下命令。`DATABASE_URL` 对应的登录角色需要 `mp_ops_readonly` 成员权限以解析租户引用，并需要搜索应用角色权限以提交请求。可选索引为 `miniapps`、`versions`、`orgs`。命令输出 job ID 后退出，worker 异步执行重建。

```sh
mp-server index rebuild --tenant tenant_example --index miniapps
```

已实现的请求库入口接受已解析的租户 ID 和类型化索引，执行短 PostgreSQL 事务。

```rust,ignore
use mp_server::{search::rebuild::request_rebuild, search_index::IndexKind};

let generation = request_rebuild(&mut connection, tenant_id, IndexKind::MiniApps)?;
```

配置搜索引擎且启用 `worker` 或 `all` 角色时，服务注册 `search_rebuild`。worker 读取 `rebuild_generation > applied_generation` 的请求，并优先恢复已有切换记录。

1. 新物理索引名 `…_g{rebuild_generation}`；`create_index(schema)`。
2. 在短 `READ COMMITTED` 事务调用 `rebuild_checkpoint` 记录水位 `W = max(search_outbox.id)`。水位读取先尝试取表级共享锁，遇到仍持有写锁的事务立即重试。PostgreSQL 的序列分配顺序可能早于提交顺序，取锁确保先分配的小 ID 对水位查询可见。
3. 用 `rebuild_keys` 按租户、索引和 UUID 游标扫描源键，每页最多 500 个。迁移 0024 限制扫描入口只能由 `mp_search_worker` 执行。每个键附最近已提交的 outbox generation，同代优先采用删除，历史为空时从 0 开始。随后复用常规投影读与构建器写入新索引，并检查 Redis 墓碑。
4. 使用 `rebuild_changes` 按 ID 升序读取 `(W, checkpoint]` 内同租户同索引的所有意图，每页最多 500 条。正常投递已经处理的记录也进入重放。别名切换前，常规 worker 仍写入旧索引。
5. 原子切换前持久化目标代、前一代和首次追平水位。首次建立别名时创建第 0 代作为回滚目标。切换与二次追平持有和常规投递共用的租户索引事务锁。第二次读取当前已提交的高水位并重放新增记录。仍在提交的业务事务保留待投递 outbox，由常规 worker 在解锁后处理。
6. PostgreSQL 在同一事务确认应用代、水位与旧代保留期限。旧代在 `retired_index` 中记录 24 小时期限，清理前再次核对当前别名指向更新的代。
7. 别名切换回执丢失时保留切换记录，并暂停这个租户索引的常规投递。下一轮核对远端别名后继续追平。已确认切换后的追平失败时，先持久化回滚决定，再恢复前一代别名并清理新索引。回滚回执丢失时，后续轮次继续确认回滚。成功后恢复常规投递。

重建扫描与首次追平期间，查询仍经旧别名读取。切换后，二次追平补齐两次水位之间的已提交记录。

重建输入的读取顺序如下。单次水位事务在扫描和引擎调用前结束。

```rust,ignore
use mp_server::search::{projection::rebuild_keys, queue::{rebuild_changes, rebuild_checkpoint}};

let start = rebuild_checkpoint(&mut connection)?;
let first_page = rebuild_keys(&mut connection, tenant_id, index, None, 500)?;
let high = rebuild_checkpoint(&mut connection)?;
let replay = rebuild_changes(&mut connection, tenant_id, index, start, high)?;
```

`SearchRebuilder::prepare` 用重建 worker 的租约构建未发布的物理索引并返回已追平的水位。每批复用常规投影构建和引擎投递，分别按物理名写入新索引和按稳定别名读取 Redis 墓碑。Redis 检查通过后才开始建立物理索引。暂存数据投递失败时，由当前租约持有者检查别名并清理尚未发布的代。

```rust,ignore
use mp_server::search::rebuild::SearchRebuilder;

let builder = SearchRebuilder::new(engine, redis, index_prefix, locales);
let replayed_through = builder.prepare(&worker_context, tenant_id, index, generation).await?;
```

## 7. 查询

### 7.1 终端 `DistSearch::search(host_ctx, q, lang, cursor, limit)`

1. 套餐 `search_tier = none` 或引擎未启用 → `SearchDisabled`（3500）。引擎错误 → `SearchUnavailable`（3501，可重试）。
2. `q` trim 后 1–64 字符（`nfr/slo-capacity-limits.md` §4 同值），否则 `InvalidParams`；语言：`lang` → `whatlang` 检测（`multilingual::detector` [搬]）→ 租户默认；`search_tier=keyword` 时只用默认语言字段，`multilingual` 及以上用检测语言字段 + 默认语言字段（`query_by=name_{l},name_{default},description_{l}`）。
3. 构造 `SearchRequest` [搬: `models.rs:87`]：`index_name` = 别名；`filters` 由 `FilterBuilder` 生成（§7.2）；`sort_by = [_text_match desc, launch_30d desc]`；`per_page = limit`；`page` 由 cursor 解码（cursor = base64url(`{page, q_hash, exp}`)，q 变化或过期 → `CursorExpired`）；`highlight_fields=[name_{l}]`；`search_tier=vector` 时 `hybrid_search=true, hybrid_alpha=0.3`（`supports_hybrid_search` 为 false 时降级关键词）。
4. **二次校验**：结果 id 集合回查发布快照（`mp-dist` §5 缓存），剔除 `listing ≠ listed` 或未绑定本宿主的（防止索引滞后泄露下架应用，架构 §P31 风险缓解）。
5. 返回 `items[{appId, name, icon_url, category, versionCode, highlight}]`、`next_cursor`。

向量套餐按当前租户别名读出物理索引，确认其中的 `embedding` 字段或 embedder 已配置维度，再调用配置的模型生成查询向量。Typesense 用 `vector_query`，Meilisearch 用 `vector` 和 `hybrid`，语义匹配权重均为 `0.3`。两个引擎各执行一次带统一宿主和租户过滤的混合请求。Typesense 原生分页。Meilisearch 1.12 先取排名前 1,000 个候选 ID，再按游标截取，避免小页的估算总数遗漏语义候选。缺少模型配置、索引向量能力或实例关闭向量搜索时，走同一引擎的关键词路径。索引或引擎不可用时返回 `3501`。 [Typesense 27 混合查询](https://typesense.org/docs/27.0/api/vector-search.html#hybrid-search) · [Meilisearch 原生混合查询](https://www.meilisearch.com/blog/meilisearch-1-6)

小程序投影查询使用与建索引相同的 locale 列表。通过 `with_localized_fields(default_locale, indexed_locales)` 绑定租户默认语言和已索引语言。显式 `language` 优先，其次是检测结果。检测无可靠结果或语言尚未建立字段时，使用租户默认语言。字段依次包括选中和默认语言的名称、描述，以及基础字段 `name`、`description`。Typesense 用 `query_by`，Meilisearch 用 `attributesToSearchOn`。只开放默认语言的调用可传入单项 locale 列表。 [Typesense 搜索参数](https://typesense.org/docs/27.1/api/search.html#search-parameters) · [Meilisearch 查询字段](https://www.meilisearch.com/blog/v1-3-release#new-feature-searchable-attributes-at-query-time)

```rust
let mut request = SearchRequest::new(tenant_index_alias, query)
    .with_localized_fields(tenant_default_locale, indexed_locales)?
    .with_filter(filter);
request.language = requested_locale;
let matches = engine.search(&request).await?;
```

当前检测把中文、英语、日语结果映射为 `zh`、`en`、`ja`。无假名的汉字短词可能在 whatlang 中被归为中文，常见日文用字会辅助选出日文，例如“天気”中的“気”。

### 7.2 过滤注入（`FilterBuilder`）

```rust
use mp_server::search::{
    filter_builder::{AllowedField, FilterBuilder},
    models::SearchRequest,
};

let filter = FilterBuilder::new(tenant_id_from_context)
    .and_eq(AllowedField::Listing, "listed")?
    .and_eq(AllowedField::HostAppIds, host_id)?;
let request = SearchRequest::new(tenant_index_alias, query).with_filter(filter);
```

调用方从已验证的上下文取得 tenant ID。构造器接受 `HostAppIds`、`Listing`、`Category`、`State`、`OrgId`，值只允许 ASCII 字母、数字、下划线和连字符。可用 `and_any_of(AllowedField::OrgId, member_org_ids)` 匹配成员组织集合，前面的租户条件始终生效。

Typesense 渲染 `tenant_id:=… && …`，Meilisearch 渲染 `tenant_id = "…" AND …`。两种表达式都经过 `filter_safety`，按完整表达式执行 2,048 字节上限和语法检查。非法输入返回 `InvalidParams`（1001）。[Typesense filter_by](https://typesense.org/docs/27.1/api/search.html#filter-parameters) · [Meilisearch 过滤语法](https://www.meilisearch.com/docs/capabilities/filtering_sorting_faceting/advanced/filter_expression_syntax)

关键词和向量请求的过滤字段均为 crate 内可见，经进程内构造器绑定。请求反序列化时拒绝任何非空过滤字段。混合查询会为两个分支合并同一租户的条件，租户冲突在访问引擎前返回 1001。

### 7.3 排序

终端：相关度 × 近 30 天启动量（Typesense 多键排序：`_text_match:desc,launch_30d:desc`；Meilisearch ranking rules：`words,typo,proximity,attribute,launch_30d:desc,exactness`）。控制台：相关度，次序 `updated_at desc`。

## 8. PG 兜底

控制台关键词查询调用 `MiniAppSearch::console`。配置引擎正常时，使用由租户范围推导的索引别名，响应标记 `fallback=false`。关闭引擎或引擎不可用时，`fallback.rs` 通过 `TenantTx` 绑定 `ab.tenant_id`，并在 SQL 中再次匹配同一租户。SQL 保留组织、分类、状态、上架及已批准宿主过滤，并排除已删除的小程序。

基础名称、翻译名称和别名用 `ILIKE` 匹配，应用 ID 用精确匹配。子串模式中的 `%`、`_`、`\` 按字面值处理。按 `pg_trgm` 相似度排序，同分按更新时间降序和 ID 升序。每页最多 20 项，按实际每页大小计算偏移，响应标记 `fallback=true`。SQL 仅投影控制台搜索所用字段。

```rust,ignore
use mp_server::search::{
    filter_builder::{AllowedField, FilterBuilder},
    models::SearchRequest,
    query::MiniAppSearch,
};

let scope = FilterBuilder::new(tenant_id_from_context)
    .and_any_of(AllowedField::OrgId, member_org_ids)?;
let request = SearchRequest::new("", keyword).with_filter(scope);
let search = MiniAppSearch::disabled();
let page = search.console(&pool, &request).await?;
```

启用引擎时，调用方用 `MiniAppSearch::with_engine(index_prefix, client)` 构造查询服务。分发侧使用 `MiniAppSearch::distribution`，该入口只接收查询请求。引擎关闭返回 `SearchDisabled`（3500），引擎不可用返回 `SearchUnavailable`（3501）。F4 交付两个关键词查询入口，业务 HTTP 路由由 MVP2 接入。

## 9. 运维接口

- `admin.search.indexes.list`：`list_indexes` + `index_state`（watermark、积压 = pending outbox 数、last_ok_at、rebuild_generation）。
- `admin.search.indexes.rebuild`：§6，异步任务，返回 `job_id`。
- `admin.search.indexes.health`：`check_health` [搬]、积压、dead 行数。
- 引擎切换（Typesense ↔ Meilisearch）：改配置 → 新引擎全量重建所有租户 → 切换 `SEARCH_ENGINE` 并重启 api 角色；无双写。

## 10. 配置

`SEARCH_ENGINE` 默认 `none`。选择 `typesense` 或 `meilisearch` 时需编译同名的 `search-*` feature。启动从 `[search.typesense]` 或 `[search.meilisearch]` 读取连接设置，`SEARCH_URL` 和 `SEARCH_API_KEY` 可覆盖所选引擎的地址和密钥。其他客户端设置继续从 `SearchConfig` 读取。

```sh
export SEARCH_ENGINE=typesense
export SEARCH_URL=http://127.0.0.1:8108
cargo run --locked -p mp-server --features search-typesense -- serve
```

在部署环境中注入 `SEARCH_API_KEY`，本地可沿用与引擎一致的配置文件值。非法选择、未编译的引擎和无效连接配置以退出码 2 拒绝启动。启用的搜索引擎断线时，`/api/v1/health/ready` 的 `checks.search.status` 为 `degraded`，其他必需依赖健康时返回 HTTP 200。选择 `none` 时不构造客户端，就绪检查显示 `disabled`。

向量索引需要先写入使用同一模型生成的文档向量，再发布租户别名。Typesense 的 `embedding` 是带 `num_dim` 的向量字段。Meilisearch 1.12 需要开启 `vectorStore`，配置名为 `embedding` 的 `userProvided` embedder，文档向量写到 `_vectors.embedding`。现有关键词投影继续可用。运行时引擎凭据要能读别名与索引配置，以及执行查询。用本地模型服务时，可在 `config/local.toml` 设置以下参数。

```toml
[search.embedding]
backend = "localhttp"

[search.embedding.local_http]
url = "http://127.0.0.1:8089/embed"
timeout_ms = 1500
```

worker 从 `SEARCH_INDEX_PREFIX` 读取索引前缀。未设置时使用 `mp_{RUN_MODE}_`，其中默认开发环境为 `mp_dev_`，生产环境为 `mp_prod_`。运营查询最大并发为 16。

| 环境变量 | `[search]` 键 | 默认值与作用 |
|---|---|---|
| `SEARCH_INDEXER_BATCH` | `indexer_batch` | 500。每轮领取 1 至 500 行，满批立即继续轮询。 |
| `SEARCH_MAX_ATTEMPTS` | `max_attempts` | 10。单行失败达到这个正数阈值后进入死信。 |
| `SEARCH_OLD_INDEX_RETENTION_HOURS` | `old_index_retention_hours` | 24。重建退役的物理索引至少保留 24 小时。 |

例如将批次调为 100 并延长旧索引回滚窗口，可以设置 `SEARCH_INDEXER_BATCH=100 SEARCH_OLD_INDEX_RETENTION_HOURS=48` 后启动 worker。现有退役记录可按已保存的截止时间继续清理。

## 11. 指标

`mp_search_outbox_pending`、`mp_search_index_lag_seconds{index_kind}`（now − 最老未处理 created_at）、`mp_search_queries_total{surface,engine,fallback}`、`mp_search_latency_seconds{surface}`、`mp_search_postcheck_dropped_total`（二次校验剔除数）、`mp_search_dead_total`。

关键词搜索按 `console` 或 `dist` 统计。在外部引擎失败后调用 PostgreSQL 的查询只计作一次兜底，并保留原配置的引擎标签。主动关闭外部搜索时使用 `engine=none`，从引擎停机告警的分子与分母中排除。

## 12. 测试点

| 层 | 用例 |
|---|---|
| L0 | `FilterBuilder`：恶意值 `x && tenant_id:=other` 被拒；输出必经 `filter_safety`；tenant 条件总在首位 |
| L0 | 同批归并取最大 generation；Delete 覆盖 Upsert |
| L1 | 两引擎工厂共用建索引、别名、幂等写删、过滤、语言字段与健康契约 |
| L2 | 两引擎都经 PostgreSQL outbox、索引 worker 和 Redis 验证旧代保护及删除墓碑 |
| L2 | 下架后终端搜索立即不可见（二次校验），索引追平后文档 listing 更新 |
| L2 | 重建中持续写入：切换后无丢失、无已删除文档回灌（墓碑） |
| L2 | 引擎停机：终端 3501、控制台走 PG 兜底并返回结果 |

双引擎矩阵运行 `search_engine_contract_test` 与 `search_indexer_contract_test`。本地 Compose 的 Typesense 开发入口可单独运行前者。命令和测试夹具见 [本地 Typesense 与双引擎测试](../../../deploy/README.md#typesense-search-profile)。
