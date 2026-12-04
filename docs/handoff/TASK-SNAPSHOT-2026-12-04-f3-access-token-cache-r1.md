# F3 UserInfo 访问令牌缓存与 R1 验收

2026-12-04 推进 F3 9.3，F3 为 69/78。

UserInfo 通过访问令牌摘要查找正缓存。内容仅包含租户 ID 和到期时间，有效期不超过 60 秒和令牌的剩余时间。命中时用现有 PostgreSQL 授权条件实时确认，完整的 scope 投影和披露审计仍在资料事务中执行。缓存缺失、损坏或与当前授权失配时使用原鉴权路径。

用户撤销授权和租户后台撤销授权从实际更新行取得 SDK 与开发者访问令牌摘要。应用只有在撤销、webhook 及相应的审计或幂等回执提交后才删除键。测试检查 webhook 和审计回滚保留缓存，其他应用键继续有效。租户后台幂等重放返回原始响应。迟到写回的旧值会被数据库拒绝，UserInfo 返回 3414 并比较删除旧值。

本地 PostgreSQL 17 和 Redis 的四组合同测试共 29 项通过。依赖本地 Chrome 和 Dimina/WASM 产物的 1 项用例按原标记跳过。

关闭默认功能后，独立 IM 的 PostgreSQL 与 Redis 配置编译检查通过。

访问令牌的其他撤销入口和剩余鉴权入口由 F3 9.3 继续跟踪。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features redis-cache \
  --test sdk_authorize_postgres_contract_test \
  --test oauth_revocation_worker_postgres_contract_test \
  --test device_registration_route_postgres_contract_test \
  --test terminal_user_postgres_contract_test --no-fail-fast -- --test-threads=1
cargo check --locked --offline -p mp-server --no-default-features \
  --features diesel-backend,im,redis-cache --bin mp-server
```
