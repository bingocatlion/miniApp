# 任务快照：f2-server-skeleton 12.4

- 日期：2026-11-05（Asia/Shanghai）
- 分支：`codex/f2-12-4-credential-limits`
- 进度：70/84；任务 12.1–12.4 完成，下一项 12.5 Redis 不可用时进程内降级。
- 本次实现：新增凭据限流规则与额度默认值；认证适配器将已验证凭据映射为稳定、非敏感身份；增加第 61 次 manifest token 请求返回 429 / 1005 的契约测试，以及 6 条默认策略覆盖测试。
- 策略额度：manifest token 60/min、manifest IP 1200/min、host 20000/min、search host 3000/min、launch.check device 30/min、OAuth token client 300/min。
- 范围边界：本次提供策略与身份适配；业务路由按路由选择凭据维度留给 f3 / MVP3。Redis 多实例故障降级仍在 12.5。
- 验证：`scripts/migrate/test-env.sh run -- env CARGO_INCREMENTAL=0 cargo test -p mp-server --no-fail-fast` 通过；`CARGO_INCREMENTAL=0 cargo clippy -p mp-server --all-targets -- -D warnings`、`node scripts/migrate/lock.mjs check`、`openspec validate f2-server-skeleton --strict`、`git diff --check` 通过。
- 关键文件：`crates/mp-server/src/middleware/rate_limit.rs`、`crates/mp-server/src/surfaces/credentials.rs`、`crates/mp-server/tests/credential_rate_limit_test.rs`。
