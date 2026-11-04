# 任务快照：f2-server-skeleton 12.2

- 日期：2026-11-04
- OpenSpec change：`f2-server-skeleton`（spec-driven）
- 任务：12.2 公开面和授权中心 IP 限流，默认 120 次 / 60 秒。
- 进度：68/84；任务 12.1–12.2 完成，下一项 12.3。
- 实现：根级 `HttpRateLimiter` 使用 IP key 和 120/60s 默认配置，覆盖 public 和 OAuth scopes。
- OAuth 错误契约：根级 limiter 会先于 OAuth scope 短路，因此在 `/oauth2` 与 `/.well-known` 的 429 body 直接添加 RFC 6749 `slow_down` 和 `error_description`。详情见 `BugFixIndex.md` BF-20261104-02。
- 测试：`should_return_1005_on_121st_request_from_same_ip` 与 `should_apply_ip_quota_to_oauth_center` 均验证同 IP 前 120 次成功，第 121 次 429 / 1005；OAuth 测试额外断言 `slow_down`。
- 后续：12.3 在身份之后按 `tenant_plan.rate_limit_rpm` 执行租户级限流。
