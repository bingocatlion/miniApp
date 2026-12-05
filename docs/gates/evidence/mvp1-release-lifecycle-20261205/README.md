# 开发者发布生命周期验收与 D1.9 交接

2026-12-05 使用独立的本机 Docker PostgreSQL 18、Redis 7 和本地包桶验收。开发者通过真实控制台登录与 TOTP 获取会话。服务进程使用受行级安全约束的数据库账号。实现提交 `19d34f49`，契约哈希 `75672254`，该提交的源码构建契约标识为 `19d34f49b38c-75672254`。

## 控制台接口

| 方法 | 路径 | 交互要点 |
|---|---|---|
| `dev.releases.list` | `GET /api/v1/dev/apps/{app}/releases` | 所属组织 Viewer 可读。发布和事件各有续页游标。 |
| `dev.releases.create` | `POST /api/v1/dev/apps/{app}/releases` | Owner/Admin，带 `expected_revision`，返回发布引用、版本号及新修订。 |
| `dev.releases.rollout` | `POST /api/v1/dev/releases/{rel}:rollout` | Owner/Admin，活动候选比例递增至 100%，复用候选号。 |
| `dev.releases.rollback` | `POST /api/v1/dev/apps/{app}/releases:rollback` | Owner/Admin，可传 `to_version_ref`，回滚分配新的稳定版号。 |
| `dev.apps.delist` | `POST /api/v1/dev/apps/{app}:delist` | Owner/Admin，填写原因，从 `listed` 转到 `delisted`，保留活动发布槽。 |
| `dev.apps.relist` | `POST /api/v1/dev/apps/{app}:relist` | Owner/Admin，填写原因，从 `delisted` 恢复原活动槽。 |

开发者写请求用 UUID v7 的 `X-Request-Id` 重试。客户端可按 `details.gates[].gate` 展示 3300 或 3003 门禁详情。遇到 3901 时用服务端返回的 `details.current_revision` 提示更新。活动发布引用 `mp_rel_…` 用于放量，版本引用 `mp_ver_…` 用于创建或指定回滚目标。

## 核验结果

- 运行中的路由目录包含全部六条方法，真实 HTTP 合同覆盖六条接口的联动。创建、历史分页和灰度放量回归均通过。
- 撤销灰度、默认历史稳定回滚、显式回滚三种路径均分配更高的新稳定号。缺历史、跨应用目标、包缺失和租户或平台强制下架均被拒绝。
- 开发者上下架往返恢复稳定 `online` 与候选 `gray`，发布号保持，清除下架原因。Redis 快照失效沿统一的发布提交路径。分发读取验证了恢复后的槽以及回滚后的新稳定号。
- PostgreSQL 核对了幂等回执和发布事件、审计、搜索 outbox、分析、Webhook、组织通知与租户管理员通知。重复请求和门禁失败没有增加业务副作用。
- 全量 Rust 契约 292 项、TypeScript SDK 214 项、契约脚本 55 项、真实 HTTP 3 项通过。生成一致性、TypeScript 类型和 API 兼容检查通过。

```sh
TEST_DATABASE_URL="$LOCAL_PG_URL" MP_TEST_REDIS_URL="$LOCAL_REDIS_URL" \
  cargo test --locked -p mp-server --no-default-features \
    --features miniapp-distribution,redis-cache \
    --test console_runtime_postgres_contract_test dev_release_runtime:: -- --test-threads=1
cargo test --locked -p mp-contract --features server
pnpm --dir sdk/console-sdk typecheck
pnpm --dir sdk/console-sdk test
```

[OpenAPI](../../../contracts/openapi.json) · [回滚与上架示例](../../../detailed-design/api/catalog.md#14-回滚与重新上架) · [全生命周期 HTTP 合同](../../../../crates/mp-server/tests/contract/dev_release_full_cycle.rs) · [D1.9 页面任务](../../../../openspec/changes/mvp1-web-pages/tasks.md)
