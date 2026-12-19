# 发布历史与灰度放量验收

2026-12-05 在本地 Docker PostgreSQL 18、Redis 7 和本地包桶上启动真实 API。测试使用需 TOTP 的开发者登录及受限数据库角色。

- **发布历史**。Viewer 可以读取本组织发布和事件历史，其他组织的小程序返回 3000。把两个发布与对应事件的创建时间设为相同后，真实分页以记录 ID 决定顺序。各自的续页返回剩余记录，游标跨时间线使用返回 1004。
- **灰度放量**。候选发布从 10% 扩到 30%，再晋升到 100%。发布引用和 `version_code` 始终相同。旧稳定发布退出活动槽。用 256 组固定设备哈希读取分发快照，确认原候选覆盖设备在扩量后继续命中，晋升后所有样本使用同一版本号。
- **授权、门禁与幂等**。Viewer 写入被拒绝，制品损坏返回 3300，缩量返回 3303。相同比例请求保持当前修订，原请求重放返回同一回执。只有两次实际放量写入发布事件、审计和分析记录，只有晋升触发搜索投影和发布 Webhook。

2 项真实 HTTP 合约通过，包含已有发布创建回归。97 条核心迁移通过正向、回滚与再执行，前后 3,599 行架构指纹一致。契约脚本 55 项、TypeScript SDK 214 项、生成物一致性和目录兼容检查均通过。

```sh
TEST_DATABASE_URL="$LOCAL_PG_URL" MP_TEST_REDIS_URL="$LOCAL_REDIS_URL" \
  cargo test --locked -p mp-server --no-default-features \
    --features miniapp-distribution,redis-cache \
    --test console_runtime_postgres_contract_test dev_release_runtime:: -- --test-threads=1
```

[历史与放量 API 示例](../../../detailed-design/api/catalog.md#13-发布历史与灰度放量-dto) · [真实 HTTP 合约](../../../../crates/mp-server/tests/contract/dev_release_history_rollout.rs)
