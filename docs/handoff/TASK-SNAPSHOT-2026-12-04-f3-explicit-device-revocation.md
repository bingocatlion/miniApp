# F3 设备吊销跨实例验收

2026-12-04 完成 F3 9.3，F3 为 70/78。

显式设备吊销入口 `DeviceRevocationService::revoke` 使用已验证的租户和宿主范围，在同一 PostgreSQL 事务内撤销设备、刷新族、访问令牌、设备会话及清单令牌，并写入已完成的 R4 任务。提交后同步删除 Redis 三类精确键。数据库层的布尔接口继续服务需要自行管理外层事务的调用方。

验收用例 `should_not_serve_cached_session_after_revocation` 使用两个独立的 HTTP 应用实例及受限数据库连接池，共享本地 Docker 中的 PostgreSQL 和 Redis。覆盖三类缓存提交后失效、迟到的会话缓存不能通过实时鉴权、同一租户下范围外的缓存、任务写入失败回滚、重复撤销，以及独立 worker 实际发布的完成消息。

七组合同共 54 项通过。六项既有端侧用例维持跳过，分别依赖 Android APK、iOS 测试目标、Kotlin 和 Swift 探针、Web 宿主产物及 Chrome 工作线程产物。已挂载的用户授权列表与撤销在 PostgreSQL 事务中验证访问令牌，UserInfo 命中缓存时仍核对当前授权。IM 凭据兑换经过代码和迁移核对，也在数据库事务中验证访问令牌及设备绑定。本轮执行范围为 F3 撤销合同，F5 的实际 IM 断连联调另有闸口。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features redis-cache \
  --test oauth_revocation_worker_postgres_contract_test --test terminal_user_postgres_contract_test \
  --test sdk_authorize_postgres_contract_test --test device_registration_route_postgres_contract_test \
  --test device_session_repository_postgres_contract_test --test device_key_repository_postgres_contract_test \
  --test manifest_token_repository_postgres_contract_test --no-fail-fast -- --test-threads=1
```
