# BF-20261125-28 精简构建下的搜索就绪契约

在只编译 Diesel 和搜索引擎的构建中，搜索就绪契约读入仓库默认配置。适配器校验先因未编译 `s3-storage` 返回 `MissingFeature { key: "STORAGE_BACKEND", feature: "s3-storage" }`，契约未到达搜索探针。

搜索就绪夹具显式选择本地存储，再校验所选搜索后端，向真实引擎发送探针。双引擎契约通过相同的工厂装配和断言验证 `checks.search=ok`。旧代保护继续走真实的 PostgreSQL outbox、Redis 墓碑和索引 worker。
