# 根级限流 429 缺少 OAuth RFC 错误字段

- 日期：2026-11-04
- 影响模块：`crates/mp-server/src/middleware/rate_limit.rs`、OAuth authorization-center response contract
- 发现于：f2 任务 12.2（IP 限流覆盖 OAuth scope）

## 现象

OAuth 授权中心请求触发根级 IP 限流时，返回 429 和错误码 1005，但 body 缺少 RFC 6749 的 `error` 与 `error_description` 字段。

## 根因

HTTP rate limiter 是根级 middleware，在请求进入 `/oauth2` scope 之前运行。它短路生成 429 后，scope 内的 `OAuthErrorFields` 无法处理该错误响应。

## 修复

根级 limiter 对 `/oauth2` 与 `/.well-known` 路径的 1005 响应直接补充 RFC 6749 字段，映射为 `error=slow_down`，保留标准错误信封、限流额度头和 `Retry-After`。

## 防回归

`ip_rate_limit_test::should_apply_ip_quota_to_oauth_center` 向 OAuth endpoint 发送同 IP 的第 121 次请求，断言 429、1005、`slow_down` 和 `error_description`。
