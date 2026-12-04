# F3 分发凭据有效期与启动配额

2026-12-04 完成 OpenSpec F3 任务 1.1，累计完成 67/78 项。本地真实服务复现了设备注册和轮换忽略清单令牌期限覆盖值，以及启动检查忽略票据期限覆盖值的问题。

默认配置提供 30 天清单令牌、7 天轮换重叠、24 小时启动票据和每设备 30 次/分钟启动检查。TOML、扁平环境变量和 `APP__DIST__*` 按既有优先级覆盖。注册和轮换使用同一个令牌期限，轮换最多保留两个未吊销令牌。启动检查对认证设备应用独立限额。新签发的期限与数据库实际截止一致。

核心迁移 `0090` 提供可指定期限的 SQL 函数，保留旧调用签名。旧接口按 30 天签发，轮换时缩至 7 天重叠。受限授权角色可调用签发但没有轮换权限。使用上一提交 `1dde6bbc` 的 90 条核心迁移升级，再回滚并重跑 91 条核心迁移，核对 2,745 行数据库结构指纹一致。角色和 RLS 脚本重复执行的结果一致。

本地 Docker 验收 46 项通过。设备注册设置扁平变量 12 天、`APP__DIST__` 变量 9 天，响应与数据库均采用 9 天。轮换按 11 天签发，新旧并存最长 5 天，更早到期的令牌保留原截止时刻。启动票据 6 小时到期，每设备额度设为 22 时第 23 次返回 HTTP 429 / 1005。原有 5 项需要宿主产物的端侧用例在本轮保持跳过。

实际服务使用 16 字节运营 JWT 密钥启动时以退出码 1 停止，错误标记 `JWT_SECRET_OPS`，输出中无凭据值。

IM 兼容宿主通过关闭默认特性的构建检查，使用 `diesel-backend,im` 组合。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server -p mp-miniapp \
  --features mp-server/redis-cache \
  --test config_load_test --test device_registration_route_postgres_contract_test \
  --test manifest_token_repository_postgres_contract_test \
  --test device_key_repository_postgres_contract_test \
  --test launch_check_device_postgres_contract_test --test credential_rate_limit_test \
  --test launch_ticket_policy --no-fail-fast -- --test-threads=1
MP_PREV_RELEASE_REF=1dde6bbc scripts/migrate/test-env.sh run -- scripts/migrate/reversibility.sh
cargo check --locked -p mp-server --no-default-features --features diesel-backend,im --bin mp-server
```
