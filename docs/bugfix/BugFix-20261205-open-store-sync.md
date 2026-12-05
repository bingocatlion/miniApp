# Open Store 同步路由与游标

Open API 已登记 `open.store.sync.push` 和 `open.store.sync.pull` 及 `mp_file.store_kv`，首次带真实数据库授权记录请求写入返回 404。接入后，在同样的受限 PostgreSQL 登录测试中验证了写入、幂等回放、旧版本冲突和删除墓碑。

版本在同一租户、应用、用户的事务级锁内分配。这样，客户端读到某版本后，该作用域内更早分配的版本已经提交。`base_version` 比较只更新匹配的键。保留墓碑让离线设备仍能发现删除，回放前重新校验实时 OAuth 授权。

接口使用契约生成器生成请求和响应。批次和单值限制分别检查，便于客户端提交合法的大批次。 [API 契约](../detailed-design/api/catalog.md#15-open-store-增量同步) [PostgreSQL 测试](../../crates/mp-server/tests/open_store_postgres_contract_test.rs)
