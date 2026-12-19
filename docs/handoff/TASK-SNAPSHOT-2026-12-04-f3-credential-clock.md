# F3 凭据有效期的统一时钟

2026-12-04 完成 OpenSpec F3 任务 1.4，累计完成 68/78 项。

- 宿主会话签发和撤销复用验签中间件的 `Clock`。签发时间决定会话期限，撤销时间写入 R5 记录。
- Host Key 服务持有宿主行锁后计算 168 小时宽限截止，数据库保存该时刻。验证请求和清理 worker 均以注入时钟比较截止，轮换审计记录同一次时钟读数。
- 设备挑战兑换在 Redis 7 原子读取设备绑定和绝对截止。认证服务以 UTC 毫秒核对到期时间，并在原子消费后复核。Redis 按键的 60 秒有效期回收挑战记录。

旧版验收命令指向预设的 `mp-identity` 和 `mp-auth` crate。当前实现位于 `mp-server` 的身份、控制台认证、分发入口及仓储，业务规则还分布于 `mp-dist` 与 `mp-miniapp`。按这些实际路径检查 F3 生产 TTL 相关实现，直接读取系统 UTC 仅见于 `mp-kernel/src/clock.rs` 的 `SystemClock`。

本地 Docker PostgreSQL 与 Redis 7 的 45 项合同通过，失败和跳过均为 0。测试使用可推进时钟核对宿主会话到期和 R5 时间戳、Host Key 宽限起止和签名拒绝，以及 Redis 尚有挑战数据时在逻辑截止瞬间返回 3411。回归也覆盖挑战一次性消费、宿主和设备隔离、密钥轮换回滚及种子幂等。

IM 兼容宿主关闭默认特性、使用 `diesel-backend,im` 组合的编译检查通过。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features redis-cache \
  --test host_app_service_postgres_contract_test --test host_app_repository_postgres_contract_test \
  --test device_registration_route_postgres_contract_test --test device_session_repository_postgres_contract_test \
  --test seed_sample_app_cli_test --no-fail-fast -- --test-threads=1
cargo check --locked -p mp-server --no-default-features --features diesel-backend,im --bin mp-server
```
