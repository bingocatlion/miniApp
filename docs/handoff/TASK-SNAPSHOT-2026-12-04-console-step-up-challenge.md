# 控制台二次认证挑战验收

2026-12-04 完成 OpenSpec `mvp1-console-write-backend` 3.1。敏感写入可在进入业务幂等事务前调用 `ConsoleMfaEnrollment::require_recent`。检查使用已验证的控制台面、身份租户、账号和会话，并重新确认会话仍然有效。证明必须同时匹配四个字段，且距验证时间小于五分钟。

没有近期证明时返回 1104 与 `details.challenge_id`。数据库在会话行锁内创建或复用 `step_up_totp` 挑战。并发签发及有效期内的再次请求保留初始截止时间和失败预算，过期后才开启下一窗口。

本地 Docker 中以受限身份服务账号和 Redis 验证无证明、同会话并发签发、固定过期时间、错误会话证明、撤销会话与过期证明。测试以 Redis 夹具提供近期证明，验证写入前检查的接受条件。挑战签发期间数据库没有新增业务幂等记录。0088 迁移执行 down/up 往返通过，原登录挑战保留，临时二次认证挑战随回退清理。

RED 触发二次认证检查的未实现桩。两项既有内存 HTTP 夹具 `should_restrict_session_when_mfa_not_enrolled` 和 `disable_mfa_rechecks_owner_and_replaces_session_privileges` 在菜单读取时返回 503。上一提交 `e6558406` 也在同样的请求上复现，夹具同时注册正式菜单路由和测试备用路由，正式路由缺少依赖。原测试与断言保留。

```sh
cargo test --locked -p mp-server --features redis-cache \
  --test console_mfa_enroll_postgres_contract_test should_reuse_step_up_challenge_without_consuming_business_key
```

实际 TOTP 验证与证明生成由 3.2 和 3.3 完成，运营审批接入由第 4 阶段验收。 [OpenSpec 进度](../../openspec/changes/mvp1-console-write-backend/tasks.md)
