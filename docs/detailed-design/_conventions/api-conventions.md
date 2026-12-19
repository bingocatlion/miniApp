# API 横切约定

> [搬: `crates/backend/src/errors/mod.rs`、`middleware/`] [参: `docs/agent-base/adr/0017-api-cross-cutting-conventions.md`、`detailed-design/_conventions/api-conventions.md`]

## 1. 面与路径前缀

| 面 | 前缀 | 身份 | 中间件链（外 → 内） |
|---|---|---|---|
| 开发者 | `/api/v1/dev` | 开发者 JWT，aud `mp-dev` | RequestId → Observability → SecurityHeaders → Cors → RateLimit → I18n → Auth → TenantIsolation → Casbin（执行顺序；`TenantIsolationMiddleware` 依赖已认证用户 [搬: `main.rs` 751–786]） |
| 租户 | `/api/v1/tenant` | 租户 JWT，aud `mp-tenant` | 同上 |
| 运营 | `/api/v1/admin` | 运营 JWT，aud `mp-ops`；`X-Tenant-Id` 可选 | 同上，Tenant 允许 system tenant 切换 |
| 公开 | `/api/v1/public` | 匿名 | Cors → RateLimit（严）→ I18n |
| 分发 | `/v1/dist` | 服务端到服务端与 SDK 主动请求：Host Key + HMAC 头签名。**dimina 自行发起的清单 GET**：URL 内长期清单令牌 `mt=mpmt_…`（dimina 原样 GET、无 header 钩子，iOS / Web 会复用旧 URL，故不能逐次签名）。例外 `POST /v1/dist/auth/code2session` 用 AppSecret | RateLimit → HostSignature 或 ManifestToken → TenantIsolation |
| 授权中心 | `/oauth2`、`/.well-known` | 设备会话 / 客户端凭据 / 匿名 | RateLimit → OAuthClientAuth |
| 开放 API | `/v1/open` | 用户 access token 或客户端 token | RateLimit → OAuthBearer → Scope |
| 健康 | `/api/v1/health/{live,ready}`、`/metrics` | 内网 | 无 |

路径风格：资源名复数、kebab-case；动作型 `POST /{resource}/{id}:verb`；不在路径中放租户 id（租户来自身份）。

## 2. 响应信封

```json
{ "code": 0, "message": "成功", "data": { } }
{ "code": 3100, "error_key": "error.package.invalid", "message": "包缺少 main/logic.js", "details": {"missing": ["main/logic.js"]}, "request_id": "req_01J…" }
{ "code": 0, "message": "成功", "data": [ ], "pagination": {"page": 1, "page_size": 20, "total": 137, "total_pages": 7} }
```

- `code` 整数；`0` 成功；错误码见 `error-codes.md`。
- `message` 按 `Accept-Language` 本地化；客户端不要解析 `message`，用 `code` / `error_key`。
- `request_id` 每个响应都带（成功响应放在响应头 `X-Request-Id`，错误响应同时放 body）。
- OAuth 端点例外：`/oauth2/*` 错误体同时含 RFC 6749 字段 `{ "error": "invalid_grant", "error_description": "...", "code": 3411, "request_id": "..." }`。
- 分发面 `/v1/dist/apps/{appId}/manifest` 成功体就是信封，dimina 解析 `data` 字段。

## 3. 分页

| 面 | 参数 | 响应 | 约束 |
|---|---|---|---|
| 控制台 | `page`（≥1，默认 1）、`page_size`（1–200，默认 20）、`sort`（`field:asc\|desc`，白名单字段） | `pagination{page,page_size,total,total_pages}` | `total` 用 `COUNT(*) OVER()` 或独立 count，超过 10 万条时 `total` 可为估算并带 `pagination.estimated=true` |
| 分发 / 开放 | `cursor`（不透明 base64url）、`limit`（1–100，默认 20） | `data.items[]`、`data.next_cursor`（null 表示结束） | cursor 编码 `(sort_key, id)`，24h 过期返回 `CursorExpired`（1004） |

排序稳定：所有列表默认 `created_at DESC, id DESC`。

## 4. 幂等与并发

- 所有 `POST/PUT/PATCH/DELETE` 接受 `request_id`（body 字段或头 `X-Request-Id`，UUID v7）。服务端在 `mp_platform.idempotency_key(tenant_id, surface, principal, request_id, request_hash, response, expires_at)` 保存 24h。
- 同 `request_id` + 同 `request_hash` → 返回缓存响应（头 `X-Idempotent-Replay: true`）；不同 hash → `RequestConflict`（3900）。
- 可更新资源带 `revision bigint`；更新请求带 `expected_revision`；不匹配 → `RevisionConflict`（3901），响应 `details.current_revision`。
- 状态机动作（`:submit-review`、`:decide`、`:rollback` 等）同时检查状态守卫，违反 → `VersionStateInvalid`（3103）等。

## 5. 限流

| 范围 | 默认 | 响应头 |
|---|---|---|
| 每 IP（公开、授权中心） | 60s / 120 次（[搬: `HttpRateLimiter`]） | `RateLimit-Limit`、`RateLimit-Remaining`、`RateLimit-Reset`、`Retry-After` |
| 每租户（控制台与开放 API） | 按套餐 `rate_limit_rpm`（基础 600 / 标准 3000 / 企业 可配） | 同上 |
| 分发 | 清单：每清单令牌 60 rpm、每 IP 1200 rpm、每宿主 ≥ 20000 rpm（默认值，可配，按容量模型头部宿主约 18.7k rpm 定）；搜索每宿主 3000 rpm；`launch.check` 每设备 30 rpm | 同上 |
| 每小程序 OAuth 客户端 | token 端点 300 rpm | 同上 |
| 登录 | 每账号 5 次失败 → 验证码；10 次 → 锁 15 分钟（[搬: `api/auth.rs` 限流器]） | — |

超限返回 `RateLimited`（1005），`retryable=true`。

## 6. 头部

| 头 | 方向 | 含义 |
|---|---|---|
| `Authorization: Bearer <token>` | 请求 | JWT（控制台）、`mpat_`（开放 API） |
| `X-Tenant-Id` | 请求 | 仅运营面；system tenant 可传公开 `mp_tnt_…` 引用或兼容 UUID 切换上下文；格式无效返回 1001，未知引用返回 1300；其他调用方忽略 |
| `X-Request-Id` | 双向 | 幂等键与追踪 |
| `X-Host-Key`、`X-Host-Ts`、`X-Host-Sign` | 请求 | 分发面服务端到服务端；终端 GET 用 query `host/ts/sign` |
| `Accept-Language` / `Content-Language` | 双向 | 语言协商 |
| `X-SDK-Version`、`X-Dimina-Version`、`X-Platform` | 请求 | SDK 上报；用于兼容判断与统计 |
| `traceparent` | 双向 | W3C 追踪（[搬: `crates/infra/observability/propagation`]） |

## 7. 语言协商

顺序：`?lang=` → 用户偏好 `users.locale` → `Accept-Language`（[搬: `I18n::parse_accept_language`]）→ 租户默认 → 平台默认 `zh-CN`。支持列表来自 `platform_settings.locales`，租户在套餐 `max_locales` 内启用子集。

## 8. 版本与兼容

| 对象 | 规则 |
|---|---|
| HTTP API | 路径 major `/api/v1`；minor 只做兼容追加（新字段、新枚举值）；客户端对未知枚举按 `unknown` 处理；major 升级后旧 major 保留 12 个月 |
| 清单 schema | `data.schema_version`（整数，首版 1）；dimina 忽略未知字段；只增不删 |
| SDK | 语义化版本；服务端保证最近 4 个 minor 完整功能；更老的同 major 保登录 / 清单 / 文件 12 个月；`X-SDK-Version` 低于 `min_sdk_version` 返回 `SdkTooOld`（1006）并附升级提示 |
| dimina | 小程序 `app.json` 可声明 `ext.minDiminaVersion`；清单按宿主上报 `X-Dimina-Version` 过滤，不满足返回 `NotInRollout`（3302）并 `details.reason=dimina_too_old` |
| wire2（IM） | `wire_major` 当前与上一主版并存 18 个月（[参: doc 29 §14]） |
| 契约 | `contracts/catalog.json` 每次合并产生 `contract_release_id`；SDK 与服务端在握手 / 健康接口报告该 id |

## 9. 安全头与 CORS

- 控制台域名白名单 CORS（[搬: `CORS_*` 配置]）；分发与开放 API 不开 CORS（服务端到服务端），`/v1/dist/search` 与清单允许宿主 WebView 场景的 `Origin: null`。
- 所有响应 `Cache-Control: no-store`，除 `/.well-known/*`（`max-age=300`）与 CDN 签名 URL 对象。
- `Strict-Transport-Security`、`X-Content-Type-Options: nosniff`、CSP 由前端 Nginx 加。
