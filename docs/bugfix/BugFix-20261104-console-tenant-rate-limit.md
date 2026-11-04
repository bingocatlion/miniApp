# BF-20261104-03：根级 IP 配额提前压低控制台租户套餐额度

## 现象

控制台接入 600 RPM 租户限流后，同 IP 的基础套餐请求仍在第 121 次返回 429；每租户套餐额度无法生效。

## 根因

`HttpRateLimiter` 在 App 根级、身份解析之前执行，并对所有非健康请求使用 120/IP 默认值。控制台需要等认证和租户解析后按套餐计数，根级限制先触发会遮蔽正确的租户额度。

## 修复

根级限流对 `/api/v1/dev`、`/api/v1/tenant`、`/api/v1/admin` 放行。各控制台 scope 在 `ConsoleTenant` 后执行 `TenantRateLimiter`，key 为已解析 tenant UUID，限额来自套餐 RPM。公开面与 OAuth 的 IP 限流维持不变。

## 回归验证

`tenant_rate_limit_test` 把根级 IP limiter 与真实控制台 surface chain 一起挂载。RED 时同 IP 第 121 次请求先得到 429；修复后同租户第 600 次仍成功、第 601 次返回 429，另一租户的自定义 2 RPM 配额独立生效。
