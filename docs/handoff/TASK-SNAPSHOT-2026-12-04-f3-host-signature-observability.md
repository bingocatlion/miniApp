# F3 宿主签名观测

F3 5.5 已完成。宿主签名中间件将 3400 与 3401 拒绝累计到 `mp_host_signature_failures_total`，每次拒绝写运行日志。成功认证按 1% 采样。事件自身仅记录状态，不包含密钥、签名、请求内容或账号标识。

本地使用 PostgreSQL 17、Redis 与受限分发角色。RED 在真实 HTTP 指标抓取中缺少计数。GREEN 中一次未知密钥与十次无效签名使计数为 11，有效签名未改变计数。抓取前后审计行数一致，宿主服务合同 18 项全通过。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server \
  --features redis-cache --test host_app_service_postgres_contract_test -- --test-threads=1
```
