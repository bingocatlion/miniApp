# F4 6.4 发布进程崩溃后的搜索投影

在一次性本机 Docker 环境中，用真实开发者账号完成登录和 MFA，调用发布接口。HTTP 200 返回后立即强制终止发布进程。此时引擎中尚无租户搜索别名，PostgreSQL 中原 `search_outbox` 行仍待处理。另起受限数据库角色的 `mp-server` worker。同一代号成功投影，数据库原行得到确认，搜索文档中的应用、上架状态、版本和代号与已提交发布一致。两个进程各自使用 Basu。 [架构约定与当前主题](../detailed-design/services/mp-server.md#84-通知订阅接口)

Typesense 27.1 与 Meilisearch 1.12.8 各通过崩溃恢复和常规发布下架合同，共 4 项。发布使用已审批的宿主绑定，并核对首次成功响应与待处理的投影行。F4 6.4 已完成，本变更累计 57/63。 [本机回执](../gates/evidence/f4-local-search-after-api-crash/receipt.json)

```sh
MP_TEST_ENV_TYPESENSE=1 MP_TEST_ENV_MEILISEARCH=1 scripts/migrate/test-env.sh run -- \
  cargo test --locked -p mp-server --features redis-cache,search-typesense,search-meilisearch \
  --test console_runtime_postgres_contract_test dev_release_runtime::sa01:: -- --test-threads=1 --nocapture
```
