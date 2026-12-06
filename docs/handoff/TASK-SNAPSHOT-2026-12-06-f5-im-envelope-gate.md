# F5 消息信封实库门禁

2026-12-06 在 `56d63b03` 上复验。专用 IM G2 新增 Wire2 v2 收件箱和同步测试步骤。它在 `im` 矩阵中使用独立 PostgreSQL 与 Redis，以 `im,redis-cache` 执行完整目标，并拒绝跳过与空套件。信封测试文件和独立 Wire2 测试目录均纳入触发范围。 [工作流](../../.github/workflows/im-g2.yml)

## 实测

| 测试目标 | 通过 | 验证范围 |
| --- | ---: | --- |
| `message_envelope_inbox_postgres_test` | 2 | PostgreSQL 收件箱分页、确认、租户范围及共享消息保留 |
| `message_envelope_sync_postgres_test` | 16 | 首次同步、宽 PTS、设备更新，以及实际 Wire2 连接上的私聊投递和断线恢复。Redis 用例跨网关，并恢复一次中断的订阅 |
| `im_send_media_channel_postgres_test` | 15 | 兼容宿主的群聊转发权限、频道和媒体事务、重复请求与失败回滚 |
| `file_v5_protocol_rpc_test` | 3 | 兼容宿主文件 RPC 的上传、下载、分片和签名操作，使用内存存储夹具 |

本机 Docker 使用 PostgreSQL 17.12 和 Redis 7.4.12。36 项全部通过，零失败、忽略及过滤。两个独立网关组件用例分别输出 `STANDALONE_ENVELOPE_WIRE2_PASS` 和 `STANDALONE_REDIS_ENVELOPE_WIRE2_PASS`。临时容器已回收。配置回归先在旧工作流上因缺少信封测试触发路径失败，补齐后配置和清单共 26 项通过。

独立群聊和图片、文件端到端收发继续由 `standalone-web-im` 验收。F5 仍为 55/59，G4 等待真机推送、实体双设备 P2P 和相应验收。新 CI 步骤本轮在本机验证。 [F5 任务](../../openspec/changes/f5-im-p2p-runtime/tasks.md) [独立 Web IM 任务](../../openspec/changes/standalone-web-im/tasks.md)

## 复跑

```bash
scripts/migrate/test-env.sh run -- scripts/test/run-cargo-test-strict.sh \
  --label im-envelope-postgres --skip-pattern '[Ss]kipping|^running 0 tests$' -- \
  cargo test --locked -p mp-server --features im,redis-cache \
  --test message_envelope_inbox_postgres_test --test message_envelope_sync_postgres_test \
  --test im_send_media_channel_postgres_test --test file_v5_protocol_rpc_test \
  -- --include-ignored --nocapture --test-threads=1
```
