# F3 控制台登录分析事件

F3 9.5 已实现。三面控制台在成功签发会话的 PostgreSQL 事务内写入 `ConsoleLogin`。代码复用 f2 的事务 outbox writer。事件载荷限定为控制台面 `aud` 和以不同用途域派生的账号摘要 `uid_hash`。

本地真实 API 的 RED 得到 0 条记录，预期 1 条。GREEN 通过 18 项控制台合约，包含错误口令无事件、成功登录的最小载荷、不含口令与令牌、同账号摘要稳定，以及 outbox 写入失败后会话与审计一同回滚，移除故障夹具后重试成功。测试进程使用受限的 `mp_identity_app` 插入权限。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server \
  --features redis-cache --test console_runtime_postgres_contract_test -- --test-threads=1
```
