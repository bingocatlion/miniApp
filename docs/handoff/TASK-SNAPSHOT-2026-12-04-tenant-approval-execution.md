# 租户审批裁决与执行

运营控制台通过 `admin.approvals.approve` 和 `admin.approvals.reject` 裁决租户封禁与解封。服务端要求近期 TOTP，按签名主体和审批归属限制范围，锁定租户与审批后复核角色、两人规则、期限和目标修订。相同请求 ID 在复核权限后重放原回执。

封禁批准在一次提交中写入租户状态和修订、审批结果、审核记录、控制台会话撤销、R7 任务及适用的通知和 Webhook。恢复后，已撤销的会话与 OAuth 凭据仍保持撤销，原有效清单令牌重新可用。发布快照在提交后逐一失效，分发入口持续读取实时租户状态。

真实 API 的 RED 用例在批准路由收到 404。后续本地 PostgreSQL 与 Redis 验证了同人拒绝、角色不符、已过期、旧修订、跨租户范围、同请求 ID 重试和并发裁决。故障注入使 R7 写入失败，审批、租户、控制台撤销和审计一并回滚。实际批准后，受限 R7 worker 消费该审批产生的唯一任务，验证访问令牌、刷新族和设备会话撤销。HTTP 使用同一枚清单令牌完成封禁前、封禁期间和恢复后的三次检查。

本地回归通过控制台合同 17 项、发布快照 7 项、R7 worker 4 项、清单及分发 17 项，共 45 项。清单套件另有 5 项按测试标记跳过，需要移动端或专用宿主构建。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features redis-cache \
  --test console_runtime_postgres_contract_test --test release_snapshot_postgres_contract_test \
  --test oauth_revocation_worker_postgres_contract_test --test manifest_token_repository_postgres_contract_test \
  -- --test-threads=1
```

到期后台清理另见 [到期清理快照](TASK-SNAPSHOT-2026-12-04-approval-expiry.md)。跨引擎浏览器写入及最终矩阵仍由 [OpenSpec 5.1 与 5.2](../../openspec/changes/mvp1-console-write-backend/tasks.md) 验收。
