# 清单令牌拒绝告警计数

`A-MANIFEST-TOKEN` 查询 `mp_manifest_token_failures_total`。本机分发 API 已导出清单请求指标，令牌拒绝计数缺失。复现测试对凭据装饰器发起七次请求，五次令牌拒绝均返回 `3404` 对应的 HTTP 401，指标端点没有输出告警依赖的计数。

凭据边界每次返回 `3404` 时按固定原因递增进程计数。缺失、格式错误、绑定不匹配归为 `invalid`，过期归为 `expired`，令牌或设备被吊销归为 `revoked`。宿主暂停和依赖不可用继续使用各自的业务错误。指标样本仅包含分类标签与计数，错误响应继续保留原有原因。

三个计数使用独立的原子值并在首次抓取时输出零值。测试覆盖缺失凭据和各拒绝结果，并从实际 Actix `/metrics` 读回 `invalid=2`、`expired=1`、`revoked=2`。规则测试用正常基线和持续峰值验证 `A-MANIFEST-TOKEN` 的告警转换。

```sh
cargo test --locked -p mp-server --test alert_rules_contract_test --test metrics_catalog_test
promtool test rules crates/mp-server/config/prometheus/alerts.mp.tests.yml
```
