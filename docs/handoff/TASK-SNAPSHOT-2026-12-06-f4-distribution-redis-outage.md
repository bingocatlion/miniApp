# F4 14.3 分发 API 的 Redis 断连演练

同一个正式 `mp-server` API 进程使用受限 PostgreSQL 账号，连接本机 Docker 中的 PostgreSQL 17 和 Redis 7。测试关闭专用回环转发，切断服务已建立的 Redis 连接和后续拨号，最后在原地址恢复转发。三个阶段各自创建两份独立的 PostgreSQL 发布，再分别首次请求清单与 `launch.check`。断连阶段的两份发布写入时 Redis 已不可达。

| 阶段 | `/ready` HTTP 与状态 | 清单 HTTP 与版本 | 启动检查 HTTP 与版本 | 重放检查跳过计数 |
|---|---|---|---|---:|
| Redis 正常 | 200 `ready` | 200，7301 | 200，7302 | 0 |
| Redis 断连 | 200 `degraded` | 200，7303 | 200，7304 | 1 |
| Redis 恢复 | 200 `ready` | 200，7305 | 200，7306 | 1 |

三次清单均返回 CDN 包链接，三次启动检查均返回 `allowed=true`、入口 `pages/index` 并签发票据。回执保存实际就绪响应、业务响应选定字段和 `/metrics` 采样值。 [本机回执](../gates/evidence/f4-local-distribution-redis-outage-20261206/receipt.json)

在本机已缓存 PostgreSQL、Redis、MinIO、Typesense、Meilisearch 镜像的条件下复跑同一目标。

```sh
MP_TEST_ENV_TYPESENSE=1 MP_TEST_ENV_MEILISEARCH=1 scripts/migrate/test-env.sh run -- \
  cargo test --locked -p mp-server --features redis-cache,search-typesense,search-meilisearch \
  --test device_registration_route_postgres_contract_test
```

全部 8 项通过，0 项失败或跳过。复跑时可设置 `MP_TEST_DIST_REDIS_RECEIPT` 为本机绝对路径，保存三个阶段的响应样本。F4 已完成 57/63。14.3 的分析历史快照降级和 PR 汇总证据仍待验收。 [OpenSpec 任务](../../openspec/changes/f4-platform-adapters/tasks.md#14-g4-闸口全部适配器过契约测试第-14-周be1be2)
