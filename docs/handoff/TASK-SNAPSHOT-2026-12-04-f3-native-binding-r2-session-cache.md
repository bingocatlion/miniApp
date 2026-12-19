# F3 原生绑定与 R2 会话缓存验收

2026-12-04 推进 F3 9.3，F3 为 69/78。

原生账号注册和登录从同一设备的匿名会话撤销写入取得摘要。注册将账号创建和 OTP 消费纳入设备绑定及新会话签发事务。注册或登录提交后，OAuth 删除对应 Redis 键并返回新会话。回滚保留原有缓存，另一台设备的会话缓存继续有效。

`TerminalUserService` 为已授权调用方提供 R2 状态转换。封禁和删除在 PostgreSQL 事务内撤销目标用户的会话，服务在提交后按摘要清理缓存。测试覆盖两台设备、回滚、其他用户、删除后返回 3414 和解封后旧会话仍失效。

本地 PostgreSQL 17 和 Redis 的六组合同测试共 31 项通过，包括真实进程上的 SDK 注册与登录。5 项依赖端侧安装或编译产物的既有用例按原标记跳过。

关闭默认功能后，独立 IM 的 PostgreSQL 与 Redis 配置编译检查通过。

9.3 剩余访问令牌的正缓存及撤销入口的同步失效。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features redis-cache \
  --test native_login_postgres_contract_test \
  --test terminal_user_postgres_contract_test \
  --test device_session_repository_postgres_contract_test \
  --test device_binding_postgres_contract_test \
  --test manifest_token_repository_postgres_contract_test \
  --test oauth_revocation_worker_postgres_contract_test --no-fail-fast -- --test-threads=1
cargo check --locked --offline -p mp-server --no-default-features \
  --features diesel-backend,im,redis-cache --bin mp-server
```
