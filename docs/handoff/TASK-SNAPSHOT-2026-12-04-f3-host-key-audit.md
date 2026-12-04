# F3 宿主与 Host Key 审计

2026-12-04 完成 OpenSpec F3 任务 4.6，累计完成 66/78 项。

宿主创建、暂停和恢复记录 STATE 审计。密钥签发、轮换和吊销记录 SECRET 审计，详情仅包含内部密钥 ID 和掩码。当前内部服务和种子入口统一归因于系统主体 `host_identity`。若再次轮换导致仍处于轮换期的旧密钥被吊销，额外记录该次吊销。业务变更和审计一并提交，审计失败则回滚。原有的重复暂停、恢复和吊销仍可安全重试。

使用本地 Docker PostgreSQL、Redis 和 MinIO 跑通 27 项合同测试，包括宿主生命周期 19 项、种子命令 4 项和敏感日志 4 项。测试核对了轮换回滚、重复请求的审计条数、种子并发重跑及凭据明文缺失。日志字段生成规则另通过 6 项 Node 测试。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features redis-cache \
  --test host_app_service_postgres_contract_test --test sensitive_logging_contract_test \
  --test seed_sample_app_cli_test -- --test-threads=1
node --test scripts/dd/gen-log-fields.test.mjs
node scripts/dd/gen-log-fields.mjs --check
```
