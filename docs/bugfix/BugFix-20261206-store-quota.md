# 应用 Store 本地配额

应用 Store 原先接受了超过设计默认上限的追加写入。宿主现在可以在构建前设置每个应用的 `storeLimitBytes`，默认 10 MiB。`StoreClient.info()` 返回应用的有效键数、已用字节和上限。用量按逻辑 UTF-8 键名与原始值计算，包含应用内各账号在本机保存的同步值和有效冲突副本。过期值和同步检查点排除在统计范围之外。超限返回 `1304` 及 `details.quota.name=store_bytes`。 [绑定设计与示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用-store-配额)

SQLite 在同一写事务中读取用量并提交更新。IndexedDB 在同一个读写事务内分页读取用量再提交。云拉取和冲突副本与同步检查点一起提交，超限时整笔回滚。既有记录保留原有格式，超过新配额的旧库仍可删除或替换数据以降低用量。 [SQLite 回归](../../sdk/core/src/app_store/quota.rs) [同步游标回归](../../sdk/core/src/app_store/sync.rs) [IndexedDB 回归](../../sdk/core/tests/wasm_app_store.rs)
