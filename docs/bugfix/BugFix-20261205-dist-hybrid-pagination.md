# Meilisearch 混合查询的小页丢失后续语义命中

在本机 Meilisearch 1.12.8 写入关键词匹配、语义匹配和另一宿主的语义匹配。原生混合接口用 `limit=1, offset=0` 返回关键词匹配和 `estimatedTotalHits=1`。同一请求改用 `offset=1` 后返回语义匹配和 `estimatedTotalHits=2`。如果用首页总数判断游标，合法的语义结果就无法继续读取。原生页码模式也呈现同样的变化。

分发查询在 Meilisearch 使用固定的候选窗口请求，只取相关应用 ID。服务端使用候选实数与当前偏移计算分页，再按 PostgreSQL 中的当前发布状态过滤。Typesense 沿用原生混合分页。双引擎真实路由合同逐页核对不同的两条结果，验证另一宿主的语义匹配被排除。 [运行验收](../gates/evidence/mvp2-dist-hybrid-search-20261205/README.md)

Meilisearch 关闭 `vectorStore` 时还会保留已有的 embedder 设置。运行时在调用查询模型前核对实例开关。如果开关在查询期间变化，收到原生 `feature_not_enabled` 后改走同一物理索引的关键词查询。真机容器合同覆盖关闭向量开关后的关键词结果与模型调用数。
