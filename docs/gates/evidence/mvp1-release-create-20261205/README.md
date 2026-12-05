# MVP1 开发者发布创建验收

2026-12-05 在本机 Docker PostgreSQL 18 和 Redis 7 上启动真实 API 进程。进程使用 PostgreSQL 非超级用户登录，该登录具有发布所需角色。测试用真实控制台登录、TOTP 和配置的本地包桶发送发布请求。

| 范围 | 已验证的行为 |
|---|---|
| 路由与权限 | `routes --json` 显示 `dev.releases.create`。Owner 和 Admin 可以发布，同租户跨组织及跨租户应用不可见。成员降为 Viewer 后，即使请求 ID 对应已有成功记录，服务端也拒绝重放。 |
| 发布门禁 | 缺已批准宿主及包损坏同时返回 `3003` 与两项详情。宿主获批后包损坏返回 `3300`。同时验证审批状态、能力及 scopes、最低 Dimina 版本、默认与显式套餐、历史存量及累计台账超额。发布角色无法直接读取套餐表或查询其他租户的配额判定。 |
| 状态和并发 | 创建候选后，全量发布以更高 `version_code` 建立稳定槽，并使应用首次上架。灰度缩量返回 `3303`，同修订并发提交只有一个成功，另一请求返回 `3901`。 |
| 原子提交 | 成功响应返回时，发布、版本状态、事件、审计、搜索投影意图、分析、组织通知和两客户端 Webhook 均已持久化。相同请求重放保持同一回执。强制通知写入出错后应用仍接受原修订的合法发布，失败时保留现有 Redis 快照，提交后移除。 |

完整核心迁移 96 条通过 up → down → up，前后 3,594 行架构指纹一致。角色及 RLS 文件连续执行两次结果一致。本轮包完整性集成使用本地存储。

发布创建、小程序元数据编辑和租户审核决定的 3 项真实 HTTP 合约通过。对象键及包完整性的 4 项单元测试通过。

```sh
TEST_DATABASE_URL="$LOCAL_PG_URL" MP_TEST_REDIS_URL="$LOCAL_REDIS_URL" \
  cargo test --locked -p mp-server --no-default-features \
    --features miniapp-distribution,redis-cache \
    --test console_runtime_postgres_contract_test dev_release_runtime::
```

测试入口 [真实 HTTP 合约](../../../../crates/mp-server/tests/contract/dev_release_runtime.rs)。请求格式见 [发布创建 API](../../../detailed-design/api/catalog.md#11-发布创建-dto)。下架业务接口和 SA-01 双引擎验收在后续任务跟踪。
