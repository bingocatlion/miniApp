# F3 批量撤销与 R2 访问令牌缓存验收

2026-12-04 推进 F3 9.3，F3 为 69/78。

R7、R8 的 worker 在每批事务取得实际撤销的访问令牌摘要。提交后删除相应 `mp:at:{hash}` 键。最后一批合并剩余刷新族和补扫返回的摘要。Redis 为每个键独立发送命令并限制并发，避免 Redis Cluster 的跨槽多键操作。事务回滚保留缓存，实时数据库授权继续约束后续请求。

R8 合同覆盖 2,500 个可撤销刷新族的三批提交、原先已撤销刷新族中的补扫令牌、终批失败及重试。R7 的批次按 worker 实际使用的刷新族 UUID 排序核对，并覆盖独立用户与客户端令牌、新签发凭据和其他租户。R2 封禁和删除精确删除目标用户的访问令牌和设备会话键，同租户其他用户的缓存继续有效。

9.3 仍需验收 R4、R5、原生登出与 OAuth 重放及重用撤销入口的访问令牌主动删键，以及剩余鉴权入口的缓存接入。

本地 PostgreSQL 与 Redis 合同套件共 33 项通过。Chrome Web Worker 用例需要本地 Dimina/WASM 产物，本轮保留其既有跳过状态。独立 IM 服务的 `diesel-backend,im,redis-cache` 特性组合编译通过。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features redis-cache \
  --test oauth_revocation_worker_postgres_contract_test \
  --test terminal_user_postgres_contract_test \
  --test sdk_authorize_postgres_contract_test \
  --test device_registration_route_postgres_contract_test \
  --test device_session_repository_postgres_contract_test --no-fail-fast -- --test-threads=1
cargo check --locked --offline -p mp-server --no-default-features \
  --features diesel-backend,im,redis-cache --bin mp-server
```
