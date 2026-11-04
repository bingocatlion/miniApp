# 任务快照：f2-server-skeleton 12.3

- 日期：2026-11-04
- OpenSpec change：`f2-server-skeleton`（spec-driven）
- 任务：身份解析后按 `tenant_plan.rate_limit_rpm` 执行控制台租户限流。
- 进度：69/84；任务 12.1–12.3 完成，下一项 12.4。
- 实现：`ConsoleTenant` 从缓存的 `TenantInfo` 读取套餐 RPM 并添加 `TenantRateLimitQuota`；`TenantRateLimiter` 按 tenant UUID 使用滑动窗口。根级 IP limiter 不再先限制控制台请求，公开和 OAuth 仍保持 IP 120/60s。
- 数据库：迁移 `2026-11-04-000020_0020_tenant_rate_limit_lookup` 添加窄 `SECURITY DEFINER` 查值函数。app role 可执行函数，但无 `mp_saas.tenant_plan` SELECT 权限；无计划时 600，计划表中的标准/自定义 RPM 原样生效。
- 验证：控制台集成测试覆盖基础租户 600/601 次、独立自定义 2 RPM；PostgreSQL 合约测试验证 app role 调用、基础 600、自定义 3000 与表权限；两个目标测试通过。
- 回归修复：根级 IP limiter 原来在第 121 次就挡住控制台套餐配额。RED / GREEN 与详情见 `BugFixIndex.md` BF-20261104-03。
- 后续：12.4 凭据维度与默认值配置，12.5 Redis 不可用时多实例本地降级。
- 边界：目前没有已挂载的 open API bearer 业务 handler；`/v1/open` 仍由根级 IP limiter 兜底。Bearer method decorator 接入时还需复用租户 RPM limiter。
