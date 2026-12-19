# F3 设备会话正缓存与换钥失效

2026-12-04 推进 F3 9.3，F3 为 69/78。OAuth 会话和 IM 凭据兑换共用设备会话正缓存。绑定以摘要为键，最长保留 60 秒，并受会话到期时间及自签发起 24 小时的限制。正常命中由 PostgreSQL 实时确认，用现有鉴权规则保留 3414 等公开行为。

换钥事务收集原设备会话和清单令牌的摘要。提交后按精确键删除，回滚保留缓存。再次使用撤销后的会话时，迟到请求重新写入的旧绑定会被拒绝并比较删除。

本地 Docker PostgreSQL 17 和 Redis 合同测试 31 项通过。实际 API 回归临时收回冷读函数权限，缓存命中仍完成实时确认并返回同一绑定。换钥失败保留原键，成功提交后在响应前删键，重新写入旧值返回 3414。5 项依赖 Android、iOS 或 Web 端侧产物的既有用例按原标记跳过。

迁移 `0093` 从 `e4edf011` 的 93 条核心迁移增量升级。回滚并重新应用 94 条核心迁移后，2,749 行结构指纹一致。

在关闭默认功能的独立 IM 配置中，启用和关闭 Redis 的两种构建均通过检查。

9.3 仍需覆盖设备会话在其他撤销入口的主动删键，以及访问令牌的正缓存和撤销。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features redis-cache \
  --test device_registration_route_postgres_contract_test \
  --test device_session_repository_postgres_contract_test \
  --test device_key_repository_postgres_contract_test \
  --test manifest_token_repository_postgres_contract_test \
  --test oauth_revocation_worker_postgres_contract_test --no-fail-fast -- --test-threads=1
MP_PREV_RELEASE_REF=e4edf011 scripts/migrate/test-env.sh run -- scripts/migrate/reversibility.sh
cargo check --locked --offline -p mp-server --no-default-features \
  --features diesel-backend,im,redis-cache --bin mp-server
cargo check --locked --offline -p mp-server --no-default-features \
  --features diesel-backend,im --bin mp-server
```
