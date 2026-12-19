# 分发搜索分页采用了引擎默认排序

相同查询和相同索引文档在 Typesense 与 Meilisearch 上排出不同的页顺序。真实接口回归中，Meilisearch 把启动量最低的应用放在首位，Typesense 的第二页读不到按近 30 天启动量排第二的应用。两个适配器此前都未传递调用方指定的排序。

Typesense 先按 `_text_match` 排序，再按 `launch_30d` 降序。Meilisearch 沿用原生相关度规则，在其 `sort` 规则中应用 `launch_30d` 降序。分发游标按引擎已扫描的页推进，PostgreSQL 分别决定这一页中哪些应用当前可返回。

双引擎合同将同词候选的启动量设为 100、50 和 1。第一条应用已经下架，首屏返回空数组和游标。随后在 PostgreSQL 中批准第二条应用的宿主绑定，第二页和第三页分别返回相应的稳定版，游标重复用于另一宿主、租户或关键词时返回 `1004`。 [分发搜索验收](../gates/evidence/mvp2-dist-search-20261205/README.md)
