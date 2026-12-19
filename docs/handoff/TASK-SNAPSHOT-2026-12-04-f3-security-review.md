# F3 身份与分发安全自查

本记录用于 F3 14.3 的评审。验证使用本机隔离 PostgreSQL 17、Redis 和 MinIO，账号、签名密钥和令牌均由测试夹具生成。

| 检查项 | 验收依据 |
| --- | --- |
| 控制台刷新令牌 | PostgreSQL 读回已消费和新签发的 `mpcr_` SHA-256 摘要，确认会话记录及令牌行无令牌明文。验证旧刷新令牌重用会吊销会话 |
| 分发及设备令牌 | 验证 `mphu_`、`mpdv_`、`mpmt_` 和 `mplt_` 的持久化摘要及其宿主、设备或小程序绑定。控制台 access JWT 按持久会话校验 |
| Host Key 与日志 | 数据库保留 Argon2id 校验值与 KMS 封装的签名材料。宿主和密钥审计只保留必要的标识及掩码。CT-27 使用合成哨兵校验配置 `Debug` 与审计落盘脱敏 |
| 控制台 audience | 真实 API 登录三个控制台，三份 access token 均可读取本面菜单。六种交叉访问均应返回 HTTP 401、业务码 1102。中间件合同另外验证拒绝发生在会话查询和 Casbin 授权之前 |
| 签名重放与时间窗 | 健康 Redis 下，两次并发提交同一合成签名只允许一次，另一条返回 3401 `replay`。时间窗含 ±300 秒边界，超界返回 3401 `stale`。Redis 断连测试覆盖既定降级及 `mp_host_sig_replay_check_skipped_total` 计数 |

Redis 断连时，已通过密钥、签名和时间窗校验的请求按既定可用性策略继续执行。该降级行为与 600 秒重放缓存的正常路径分别有回归测试。 [验签设计](../detailed-design/services/mp-identity.md)

本次共通过 65 项 Rust 测试，其中 61 项为合同组，1 项实际 API 用例覆盖三种面内成功与六种跨面拒绝，2 项检查签名时间窗，1 项检查 JWT 密钥配置。清单套件内 5 项需要独立客户端制品的原生账号用例保持原有忽略状态。日志字段生成 6 项和菜单 key 9 项另行通过。 [本地回执](../gates/evidence/f3-local-security-review-20261204/receipt.json)

草稿 PR #3 收录本次安全自查清单、三面真实 Chromium 联调记录及各应用菜单 key 清单。PR 的文件差异为本地验收回执。F3 3.6、14.3 和 F8 1.7 已完成验收。 [草稿 PR](https://github.com/bingocatlion/miniApp/pull/3)

## 本地复现

```sh
scripts/migrate/test-env.sh run -- scripts/test/run-cargo-test-strict.sh --label f3-security-review -- \
  cargo test --locked -p mp-server --features redis-cache --no-fail-fast \
  --test sensitive_logging_contract_test --test console_chain_order_test \
  --test console_refresh_postgres_contract_test --test host_app_service_postgres_contract_test \
  --test device_session_repository_postgres_contract_test --test host_session_repository_postgres_contract_test \
  --test manifest_token_repository_postgres_contract_test --test launch_ticket_repository_postgres_contract_test \
  -- --test-threads=1

scripts/migrate/test-env.sh run -- scripts/test/run-cargo-test-strict.sh --label f3-console-audience -- \
  cargo test --locked -p mp-server --features redis-cache \
  --test console_runtime_postgres_contract_test -- \
  development_seed_logs_in_all_surfaces_and_serves_the_current_menu_keys --exact

cargo test --locked -p mp-server --features redis-cache --lib surfaces::host_signature::tests::
cargo test --locked -p mp-server --features redis-cache --test config_load_test -- \
  should_fail_startup_when_jwt_secret_shorter_than_32_bytes --exact
node --test scripts/dd/gen-log-fields.test.mjs
node scripts/dd/gen-log-fields.mjs --check
```
