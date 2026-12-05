# OAuth 令牌告警计数

`A-OAUTH-FAIL` 和 `A-OAUTH-REUSE` 的 Prometheus 表达式依赖令牌拒绝与刷新重用计数。修复前，真实 Device 与开发者表单处理器返回预期的认证错误，但 `/metrics` 中没有对应的 `invalid_client` 样本。

两个 `POST /oauth2/token` 处理器在授权结果确定后记录一次。授权类型只取 `authorization_code`、`refresh_token`、`client_credentials` 或 `other`。失败原因取稳定业务分类，依赖不可用计为 `server_error`，正常限流沿用 HTTP 请求计数。重用告警的总数与令牌失败指标里的 `reuse` 样本来自同一组计数器。

告警的分母沿用 OAuth 路由的 POST 请求计数。Prometheus 用例验证普通授权失效不会触发失败率告警，并验证持续失败率和重用速率分别达到告警条件时的状态变化。

告警与指标目录合同 6 项、隔离 PostgreSQL 17 OAuth 合同 16 项通过，均无失败或忽略。两条刷新路径都在真实令牌轮换后输出一次重用，后续被撤销的请求进入普通失效计数。 [本机验收回执](../gates/evidence/f2-oauth-alerts-20261205/receipt.json)

```sh
cargo test --locked -p mp-server --features mq-nats,tenant-audit \
  --test alert_rules_contract_test --test metrics_catalog_test
scripts/migrate/test-env.sh run -- scripts/test/run-cargo-test-strict.sh \
  --label oauth-postgres -- cargo test --locked -p mp-server \
    --features mq-nats,tenant-audit --test sdk_authorize_postgres_contract_test -- --test-threads=2
promtool test rules crates/mp-server/config/prometheus/alerts.mp.tests.yml
```
