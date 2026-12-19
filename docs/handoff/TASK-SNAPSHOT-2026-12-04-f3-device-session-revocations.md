# F3 设备会话撤销缓存验收

2026-12-04 推进 F3 9.3，F3 为 69/78。原生设备登出、R5 宿主用户撤销、R7 租户封禁和 R8 宿主封禁会在提交后删除受影响的设备会话缓存。

登出限定当前设备并删除它的多枚旧会话键。R5 的分发进程与读取设备会话的认证进程共享 Redis 命名空间，签名撤销限定宿主和用户。R7、R8 从受租约保护的最后一批 PostgreSQL 写入取得摘要，保留任务创建后签发的会话和范围外的缓存。R7 保留清单缓存。R8 继续删除原有撤销范围内的清单缓存。

原生登出、R5 和 R8 的回滚注入均检查缓存保留。数据库继续约束每次鉴权，Redis 失败或旧绑定迟到写入时，已吊销的会话仍返回 3414。

本地 Docker PostgreSQL 17 与 Redis 的六组合同测试共 16 项通过。完成事件只包含任务 ID 和原因的订阅测试同批通过。

关闭默认功能后，独立 IM 的 PostgreSQL 与 Redis 配置编译检查通过。

9.3 仍需验收 R2 与原生账号绑定路径的主动删键，以及访问令牌正缓存和各撤销入口的失效。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features redis-cache \
  --test device_registration_route_postgres_contract_test \
  --test device_session_repository_postgres_contract_test \
  --test device_key_repository_postgres_contract_test \
  --test device_binding_postgres_contract_test \
  --test terminal_user_postgres_contract_test \
  --test oauth_revocation_worker_postgres_contract_test --no-fail-fast -- --test-threads=1
cargo check --locked --offline -p mp-server --no-default-features \
  --features diesel-backend,im,redis-cache --bin mp-server
```
