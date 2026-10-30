# Spec Delta

## Purpose

定义搜索投影的引擎选择、每租户索引与别名、outbox 同事务写入与索引 worker、带水位的重建、过滤表达式安全与 PostgreSQL `pg_trgm` 兜底，使搜索索引始终可从 PostgreSQL 重建且不跨租户泄露。

## ADDED Requirements

### Requirement: 搜索引擎选择
系统 SHALL 按 `SEARCH_ENGINE ∈ {none, typesense, meilisearch}` 选择引擎，默认 `none`；`typesense`、`meilisearch` 分别需要 feature `search-typesense`、`search-meilisearch`，未编译或值非法时 MUST 启动失败；引擎不可达不阻塞就绪（`checks.search="degraded"`）。

#### Scenario: none 引擎
- **WHEN** `SEARCH_ENGINE=none` 启动
- **THEN** 不创建任何引擎连接，outbox 写入照常进行

### Requirement: 每租户索引与别名
每类索引 SHALL 以物理名 `{prefix}{kind}_{tenant_uuid 去连字符}_g{generation}` 按租户独立创建（`kind ∈ {miniapps, versions, orgs}`，`prefix = SEARCH_INDEX_PREFIX`，默认 `mp_{env}_`），读写一律经别名 `{prefix}{kind}_{tenant}` 指向当前代；MUST NOT 建跨租户的全局索引。

#### Scenario: 新租户首次写入
- **WHEN** 租户 T 的第一条 miniapps 文档被投影
- **THEN** 引擎中存在物理索引 `mp_dev_miniapps_{T}_g0` 与指向它的别名 `mp_dev_miniapps_{T}`（`env=dev`）

### Requirement: outbox 同事务写入
需要投影的域 SHALL 在业务事务内写 `mp_search.search_outbox(tenant_id, index, doc_id, op, generation)`，`generation` 取全局序列 `mp_search.generation_seq`，`payload` 为空；业务事务回滚时 MUST 不留下 outbox 行。

#### Scenario: 事务回滚
- **WHEN** 写入 outbox 后业务事务因约束失败回滚
- **THEN** `search_outbox` 中无该行

#### Scenario: generation 单调
- **WHEN** 同一文档连续写入两条 outbox
- **THEN** 后一条的 `generation` 大于前一条

### Requirement: 索引 worker 投影
`search_indexer` worker SHALL 在租约下每批最多处理 500 条未处理 outbox：同批按 `(tenant, index, doc_id)` 只保留最大 generation，Delete 覆盖 Upsert；Upsert 时读取 PostgreSQL 当前行构造文档，行不存在或已 tombstoned 转为 Delete；引擎侧文档 generation ≥ 本次时跳过；成功后标记已处理并推进 `index_state.watermark`。

#### Scenario: 同批归并
- **WHEN** 同一批中同一文档有 Upsert(g=5)、Delete(g=7)、Upsert(g=6)
- **THEN** 引擎只执行一次删除

#### Scenario: 旧代不覆盖新代
- **WHEN** 引擎中文档 generation 为 9，worker 处理该文档 generation 8 的 Upsert
- **THEN** 引擎文档保持 generation 9 的内容

### Requirement: 投影失败与死信
单条处理失败 SHALL 使 `attempts + 1`，`attempts ≥ 10`（`SEARCH_MAX_ATTEMPTS`）时置 `processed_at` 并计入 `mp_search_dead_total`；引擎不可达时整批不标记并退避重试，MUST NOT 计入 attempts。

#### Scenario: 引擎停机
- **WHEN** 引擎停机 10 分钟期间产生 100 条 outbox，随后引擎恢复
- **THEN** 停机期间这些行 `attempts` 仍为 0，恢复后全部被投影

### Requirement: 带水位的重建
重建请求 SHALL 只递增 `index_state.rebuild_generation`；`search_rebuild` worker 建新物理索引、记录水位 W = 当时最大 outbox id、全量扫描 PostgreSQL 写入新索引（跳过 24 小时墓碑中晚于扫描时刻删除的文档）、追平 `id > W` 的 outbox、原子切换别名并再追平一次；旧索引保留 24 小时；任一步失败删除新索引且别名不动。

#### Scenario: 重建中持续写入
- **WHEN** 重建扫描期间新增 50 个文档并删除 10 个文档
- **THEN** 切换后新索引包含新增的 50 个、不含被删除的 10 个，且重建期间查询始终返回结果

#### Scenario: 重建失败
- **WHEN** 重建在全量扫描阶段因引擎错误失败
- **THEN** 新物理索引被删除，别名仍指向旧索引，`index_state` 记录错误

### Requirement: 过滤表达式安全
所有引擎查询的过滤表达式 SHALL 由构造器生成：首条永远是 `tenant_id:={ctx.tenant}`，字段只能取白名单枚举（`host_app_ids`、`listing`、`category`、`state`、`org_id`），值只允许 `[A-Za-z0-9_-]`；最终字符串 MUST 再经 `filter_safety` 校验（字符白名单、长度 ≤ 2048、拒绝语句串联与向量子句）；违反返回 `InvalidParams`（1001）。

#### Scenario: 注入尝试
- **WHEN** 控制台 `category` 参数为 `x && tenant_id:=other`
- **THEN** 返回 `code=1001`，不向引擎发出查询

#### Scenario: 租户条件在首位
- **WHEN** 构造任意合法过滤
- **THEN** 输出字符串以 `tenant_id:=` 开头

### Requirement: 多语言字段
文档 SHALL 按 locale 后缀映射（`zh-CN→zh`、`en-US→en`、`ja-JP→ja`）生成 `name_{l}`、`description_{l}` 字段并使用对应语言分词配置；无 `lang` 时用语言检测结果，检测失败回落租户默认语言。

#### Scenario: 日文检索
- **WHEN** 文档含 `name_ja="天気予報"`，以 `q="天気"` 且无 `lang` 查询
- **THEN** 语言检测为 `ja`，查询字段包含 `name_ja` 并命中该文档

### Requirement: PostgreSQL pg_trgm 兜底
控制台搜索在 `SEARCH_ENGINE=none` 或引擎不可用时 SHALL 回落 PostgreSQL：在当前租户内按名称 / 别名 `ILIKE` 与 `similarity` 排序，`limit ≤ 20`，`q` 中 `%`、`_`、`\` 被转义，响应标记 `fallback=true`；分发面搜索 MUST NOT 回落，返回 `SearchDisabled`（3500）或 `SearchUnavailable`（3501）。

#### Scenario: 引擎停机时控制台搜索
- **WHEN** 引擎停机时控制台以 `q="天气"` 搜索
- **THEN** 返回租户内匹配结果且 `fallback=true`

#### Scenario: 通配符转义
- **WHEN** 以 `q="%"` 兜底搜索
- **THEN** 只匹配名称中含字面 `%` 的小程序

#### Scenario: 分发面不回落
- **WHEN** 引擎停机时分发面搜索
- **THEN** 返回 `code=3501`，PostgreSQL 无兜底查询

### Requirement: 两引擎共用契约测试
Typesense 与 Meilisearch 实现 SHALL 通过同一组契约断言：建索引、别名切换、upsert、delete、过滤、语言字段命中、generation 防旧覆盖与健康检查。

#### Scenario: 契约矩阵
- **WHEN** CI 以 `--features search-typesense,search-meilisearch` 运行 `search_engine_contract_test`
- **THEN** 同一测试集合对两个引擎容器全部通过
