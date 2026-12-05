# SA-01 发布、搜索与下架验收

2026-12-05 使用独立的本机 Docker PostgreSQL 18、Redis 7、Typesense 27.1 和 Meilisearch 1.12.8。用真实开发者登录、TOTP 会话和本地包桶执行 `dev.releases.create`、`dev.apps.delist`。数据库以非超级用户角色服务，原生搜索消费者在独立的受限角色和真实租约下处理业务 outbox。

| 引擎 | 上线稳定版 | 已处理的发布投影 | 已处理的下架投影 | 分发搜索命中数 |
|---|---:|---:|---:|---|
| Typesense | 1000 | generation 2 | generation 4 | 发布后 1 / 下架投影前 0 / 投影后 0 |
| Meilisearch | 1000 | generation 2 | generation 4 | 发布后 1 / 下架投影前 0 / 投影后 0 |

- 测试预置审批版本、实际包、宿主绑定及空原生索引。真实发布 API 建立稳定槽和候选槽，其业务记录驱动索引。签名分发搜索返回该小程序和稳定版本号。
- 通知写入失败时下架事务回滚，同一请求仍可提交。成功下架保留活动发布和版本号，两个版本转为 `offline`。重复请求返回原回执，审计、发布事件、分析、Webhook 和组织通知各保留一份。
- 下架提交后，消费者暂停，原生索引仍显示 `listed`，分发查询即时过滤该应用。消费者处理下架 generation 后，原生索引显示 `delisted`，分发搜索仍无命中。
- 原清单令牌请求返回 HTTP 404 和 `3301`。签名启动检查返回 `allowed=false`、`reason=delisted`、`action=keep`。

双引擎 SA-01、发布创建和双引擎断线恢复共 5 个真实运行合同通过。契约脚本 55 项和 TypeScript SDK 214 项通过，目录生成与兼容检查通过。

## 复跑

四个本地容器的连接地址和搜索测试凭据以环境变量传入。PostgreSQL 测试连接需能创建一次性测试库和受限服务角色，两种搜索引擎地址需绑定 `127.0.0.1`。

```sh
TEST_DATABASE_URL="$LOCAL_PG_URL" MP_TEST_REDIS_URL="$LOCAL_REDIS_URL" \
MP_TEST_TYPESENSE_URL="$LOCAL_TYPESENSE_URL" MP_TEST_TYPESENSE_API_KEY="$LOCAL_TYPESENSE_KEY" \
MP_TEST_MEILISEARCH_URL="$LOCAL_MEILI_URL" MP_TEST_MEILISEARCH_API_KEY="$LOCAL_MEILI_KEY" \
  cargo test --locked -p mp-server --no-default-features \
    --features miniapp-distribution,redis-cache,search-typesense,search-meilisearch \
    --test console_runtime_postgres_contract_test dev_release_runtime::sa01:: \
    -- --test-threads=1 --nocapture
```

[SA-01 合约测试](../../../../crates/mp-server/tests/contract/dev_release_sa01.rs) · [下架 API](../../../detailed-design/api/catalog.md#12-开发者下架-dto)
