# 控制台 TOTP 登录与登记兼容性

OpenSpec `mvp1-console-write-backend` 3.3 在现有登录和登记 API 上发布当前会话的近期 TOTP 证明。有效来源包括登录直接提交验证码、无 Bearer 的登录挑战验证和首次登记确认。服务以提交事务内的验证时间为准，为该次会话保存 300 秒证明。

恢复码交换与刷新仍使用原有令牌合同，均不创建证明。登记升级保留原会话 ID，并吊销旧 MFA 状态对应的访问权限。退出后依旧按数据库会话状态拒绝旧令牌。登录或登记已经提交时，Redis 写入异常保留正常凭据响应，敏感写入继续要求有效证明。

本地 Docker 中，新增正式 API 用例先复现登记成功后 Redis 缺少 `mp-ops` 证明，接入后通过。MFA 合同 3/3、正式 API 合同 14/14。三类凭据触发真实 PostgreSQL 和 Redis 读写，其中开发者覆盖登录直接携带 TOTP、租户覆盖无 Bearer 的 TOTP 挑战、运营覆盖首次登记和恢复码。用例还验证旧访问令牌失效、刷新和退出。

本地 Chrome 三面登录、权限与退出旅程 3/3，安全旅程 8/8。浏览器登录复跑使用本机可执行的 pnpm 12.18.0。固定版本 12.10.1 的本地可执行文件启动时返回 `ENOEXEC`。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features redis-cache \
  --test console_mfa_enroll_postgres_contract_test \
  --test console_runtime_postgres_contract_test -- --test-threads=1
node --test web/e2e/console-live-login.mjs
node --test web/e2e/console-live-security.mjs
```

[身份服务设计](../detailed-design/services/mp-identity.md) · [OpenSpec 任务](../../openspec/changes/mvp1-console-write-backend/tasks.md)
