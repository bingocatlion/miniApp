# BF-20261125-21 搜索墓碑的缓存前缀

真实搜索投递成功处理了删除，但在测试环境预期的 `mp:staging:search:tomb:…` 找不到代号 7。投递和重建直接发送逻辑键，Redis 实际使用 `mp:search:tomb:…`。部署配置无法限制这条路径的物理命名空间。

两个 worker 改用同一个 `mp-infra` 缓存入口。发送前用 `CacheKeyspace` 替换前缀并校验逻辑键。代号比较沿用十进制字符串排序，在同一条 Redis 脚本中完成比较和带 TTL 写入。缓存不可用仍会延迟投递或阻止重建修改索引。

真实 PostgreSQL、Redis、Typesense 和 Meilisearch 的 11 项契约覆盖物理键、24 小时 TTL、重建重放、引擎不可用和别名恢复。已有环境的物理键兼容配置见 [搜索服务设计](../detailed-design/services/mp-search.md)。
