# Redis 限流故障未按实例降级

- 日期：2026-11-05
- 影响模块：`crates/mp-server/src/middleware/rate_limit.rs`
- 发现于：f2 任务 12.5

## 现象

Redis 限流连接初始化失败时使用全局额度的进程内 limiter；运行期间 Redis 命令失败则直接放行请求。多实例降级会扩大允许总量，运行期故障甚至完全取消限流。

## 根因

后端结果只有允许和限流两种状态，不能表达共享后端不可用；初始化 fallback 也没有读取 `MP_INSTANCE_COUNT`。

## 修复

后端显式返回不可用状态。初始化失败和请求期失败都会转入进程内固定窗口，额度按 `floor(全局额度 / MP_INSTANCE_COUNT)` 拆分。响应限流头使用实际降级额度。共享后端恢复后自动继续使用 Redis。

## 防回归

`redis_rate_limit_fallback_test` 覆盖 Redis 未启用时的启动降级，以及共享后端运行期不可用；三实例、全局额度 120 时，第 41 次请求返回 HTTP 429、错误码 1005，额度头为 40。
