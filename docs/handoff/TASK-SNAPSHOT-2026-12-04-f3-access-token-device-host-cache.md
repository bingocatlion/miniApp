# F3 设备与宿主会话撤销缓存验收

2026-12-04 推进 F3 9.3，F3 为 69/78。

R4 换钥、R5 宿主用户撤销和原生登出已接入同一个提交后访问令牌缓存清除流程。PostgreSQL 返回本事务实际撤销且原有效期未过的摘要。目标刷新族以现有设备、租户和宿主规则确定。

修复前的本地合同测试在原生登出和 R5 返回成功后仍能读取旧缓存。回归覆盖设备换钥与宿主撤销的签名请求、原生登出、注入完成记录失败后的事务回滚，以及范围外的访问令牌缓存。

本地 Docker 的 PostgreSQL 和 Redis 合同套件共 33 项通过。依赖 Chrome 与 Dimina/WASM 产物的 Web Worker 用例保持既有跳过状态。

仍需验证 OAuth 授权码重放和刷新令牌重用的访问令牌主动清除，并核对剩余的访问令牌鉴权入口。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features redis-cache \
  --test oauth_revocation_worker_postgres_contract_test \
  --test terminal_user_postgres_contract_test \
  --test sdk_authorize_postgres_contract_test \
  --test device_registration_route_postgres_contract_test \
  --test device_session_repository_postgres_contract_test --no-fail-fast -- --test-threads=1
```
