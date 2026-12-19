# F3 OAuth 重放与重用的访问令牌缓存验收

2026-12-04 推进 F3 9.3，F3 为 69/78。

SDK 与机密客户端调用 `/oauth2/token` 时，已消费的授权码按原授权码范围撤销访问令牌。已使用的刷新令牌按刷新族撤销访问令牌。两个入口从已更新且未过期的数据库记录取得摘要，事务提交后删除对应 Redis 键，再返回 3411 或 3415。刷新重用的撤销记录和 webhook 保持同事务写入。

修复前的本地测试分别复现 SDK 授权码重放和机密客户端刷新重用后的缓存残留。回归覆盖四种入口、其他设备提交已消费授权码、历史代次访问令牌，以及 webhook 写入失败后的回滚。

本地 Docker PostgreSQL 与 Redis 合同套件通过 33 项。依赖 Chrome 和 Dimina/WASM 产物的 Web Worker 用例保持既有跳过状态。关闭 Redis 特性的 `miniapp-sdk-oauth` 构建检查通过。剩余访问令牌鉴权入口及 9.3 的整体验收继续跟踪。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features redis-cache \
  --test sdk_authorize_postgres_contract_test --test oauth_revocation_worker_postgres_contract_test \
  --test terminal_user_postgres_contract_test --test device_registration_route_postgres_contract_test \
  --test device_session_repository_postgres_contract_test --no-fail-fast -- --test-threads=1
cargo check --locked --offline -p mp-server --no-default-features --features miniapp-sdk-oauth --lib
```
