# 错误码词典

> [搬: `crates/backend/src/errors/mod.rs` `ErrorCode` 枚举与 `http_status()`、`i18n_key()`]。规则：同一语义只用一个码；词典之外的码不得出现在公开接口；`i18n key` 必须在 `locales/{zh-CN,en-US,ja-JP}.toml` 三份都有。

| 码 | 名 | HTTP | 可重试 | i18n key | 含义 / 触发 |
|---|---|---|---|---|---|
| 0 | Ok | 200 | — | `success.*` | 成功 |
| 1000 | General | 500 | 否 | `error.general` | 未分类内部错误，内部原因只进日志 |
| 1001 | InvalidParams | 400 | 否 | `error.params.invalid` | 参数校验失败，`details.fields[]` |
| 1002 | ResourceNotFound | 404 | 否 | `error.resource.not_found` | 通用未找到 |
| 1003 | ServiceUnavailable | 503 | 是 | `error.service.unavailable` | 依赖不可用（DB、Redis、S3） |
| 1004 | CursorExpired | 400 | 否 | `error.cursor.expired` | 游标过期或非法 |
| 1005 | RateLimited | 429 | 是 | `error.rate_limited` | 限流，`Retry-After` |
| 1006 | SdkTooOld | 426 | 否 | `error.sdk.too_old` | `X-SDK-Version` < `min_sdk_version` |
| 1100 | AuthFailed | 401 | 否 | `error.auth.failed` | 用户名口令错误 |
| 1101 | TokenExpired | 401 | 否 | `error.auth.token_expired` | 客户端应刷新后重放一次 |
| 1102 | TokenInvalid | 401 | 否 | `error.auth.token_invalid` | 签名、aud、吊销 |
| 1103 | PermissionDenied | 403 | 否 | `error.permission.denied` | Casbin 拒绝或资源非本组织 |
| 1104 | MfaRequired | 401 | 否 | `error.auth.mfa_required` | 需要 TOTP，`details.challenge_id` |
| 1105 | CsrfInvalid | 403 | 否 | `error.auth.csrf` | 预留（BFF Cookie 模式） |
| 1200 | UserDisabled | 403 | 否 | `error.user.disabled` | |
| 1201 | UserExists | 409 | 否 | `error.user.exists` | |
| 1202 | PasswordMismatch | 400 | 否 | `error.password.mismatch` | |
| 1203 | PasswordWrong | 400 | 否 | `error.password.wrong` | |
| 1206 | DeviceLimitExceeded | 403 | 否 | `error.user.device_limit` | 单用户设备数超 `tenant_plan.max_devices_per_user` |
| 1300 | TenantNotFound | 404 | 否 | `error.tenant.not_found` | |
| 1301 | TenantSuspended | 403 | 否 | `error.tenant.suspended` | 租户被封禁，所有面拒绝 |
| 1302 | TenantAccessDenied | 403 | 否 | `error.tenant.access_denied` | 跨租户访问 |
| 1303 | TenantInactive | 403 | 否 | `error.tenant.inactive` | 租户 pending |
| 1304 | TenantQuotaExceeded | 403 | 否 | `error.tenant.quota_exceeded` | `details.quota{name,limit,used}` |
| 1400 | MenuNotFound | 404 | 否 | `error.menu.not_found` | |
| 1600 | FileNotFound | 404 | 否 | `error.file.not_found` | |
| 1601 | FileTooLarge | 413 | 否 | `error.file.too_large` | 单文件超系统硬上限 |
| 1602 | FileTypeNotAllowed | 415 | 否 | `error.file.type` | |
| 1603 | FileUploadIncomplete | 409 | 否 | `error.file.incomplete` | 分片未齐 |
| 2000–2006 | 校验类（UsernameRequired…） | 400 | 否 | `validation.*` | [搬] 原样保留 |
| 3000 | MiniAppNotFound | 404 | 否 | `error.miniapp.not_found` | |
| 3001 | MiniAppSuspended | 403 | 否 | `error.miniapp.suspended` | |
| 3002 | MiniAppNameTaken | 409 | 否 | `error.miniapp.name_taken` | 同租户同名 |
| 3003 | MiniAppHostNotBound | 409 | 否 | `error.miniapp.host_not_bound` | 发布前无宿主绑定 |
| 3004 | CapabilityNotDeclared | 403 | 否 | `error.miniapp.capability` | `details.capability` |
| 3100 | PackageInvalid | 400 | 否 | `error.package.invalid` | `details.violations[]` |
| 3101 | PackageTooLarge | 413 | 否 | `error.package.too_large` | 超套餐 |
| 3102 | PackageAppIdMismatch | 400 | 否 | `error.package.appid_mismatch` | |
| 3103 | VersionStateInvalid | 409 | 否 | `error.version.state` | `details{from,action}` |
| 3104 | VersionNotFound | 404 | 否 | `error.version.not_found` | |
| 3105 | PackageScanFailed | 400 | 否 | `error.package.scan_failed` | 静态扫描命中禁用项 |
| 3200 | ReviewRequired | 409 | 否 | `error.review.required` | |
| 3201 | ReviewAlreadyDecided | 409 | 否 | `error.review.decided` | |
| 3202 | ReviewerConflict | 403 | 否 | `error.review.reviewer_conflict` | 审本人提交 |
| 3203 | PlatformReviewPending | 409 | 否 | `error.review.platform_pending` | |
| 3204 | ReviewNotClaimed | 409 | 否 | `error.review.not_claimed` | 未领取不能裁决 |
| 3300 | ReleaseGateFailed | 409 | 否 | `error.release.gate` | `details.gates[]` |
| 3301 | MiniAppDelisted | 404 | 否 | `error.release.delisted` | 清单不返回 |
| 3302 | NotInRollout | 404 | 否 | `error.release.not_in_rollout` | `details.reason` |
| 3303 | RolloutRatioInvalid | 400 | 否 | `error.release.ratio` | 0–100 整数且不低于当前 |
| 3400 | HostKeyInvalid | 401 | 否 | `error.host.key_invalid` | Host Key 不存在 / 已吊销 |
| 3404 | ManifestTokenInvalid | 401 | 否 | `error.host.manifest_token` | 清单令牌 `mpmt_` 无效 / 过期 / 吊销 / 不属于该 appId 所在宿主（`details.reason`）；dimina 视为清单失败，继续运行本地包 |
| 3401 | SignatureInvalid | 401 | 否 | `error.host.signature` | 时间窗 ±300s |
| 3402 | CodeExpired | 400 | 否 | `error.host.code_expired` | 兼容 code2session |
| 3403 | HostAppSuspended | 403 | 否 | `error.host.suspended` | |
| 3410 | OAuthInvalidClient | 401 | 否 | `error.oauth.invalid_client` | `error=invalid_client` |
| 3411 | OAuthInvalidGrant | 400 | 否 | `error.oauth.invalid_grant` | code 过期 / 已用 / PKCE 不符 |
| 3412 | OAuthInvalidScope | 400 | 否 | `error.oauth.invalid_scope` | 未申请或租户禁用 |
| 3413 | OAuthConsentRequired | 403 | 否 | `error.oauth.consent_required` | 需弹同意页，`details.scopes[]` |
| 3414 | OAuthTokenRevoked | 401 | 否 | `error.oauth.revoked` | |
| 3415 | OAuthRefreshReuse | 401 | 否 | `error.oauth.refresh_reuse` | 整族吊销 |
| 3416 | OAuthDomainNotAllowed | 403 | 否 | `error.oauth.domain` | `mp.request` 域名不在白名单 |
| 3417 | OAuthRedirectMismatch | 400 | 否 | `error.oauth.redirect` | |
| 3419 | OAuthInsufficientScope | 403 | 否 | `error.oauth.insufficient_scope` | 开放 API token 缺少所需 scope（RFC 6750 `insufficient_scope`）；3412 只用于授权与 token 端点请求了非法 scope |
| 3418 | OAuthClientAuthRequired | 401 | 否 | `error.oauth.client_auth` | |
| 3500 | SearchDisabled | 404 | 否 | `error.search.disabled` | |
| 3501 | SearchUnavailable | 503 | 是 | `error.search.unavailable` | |
| 3600 | AnalyticsDisabled | 404 | 否 | `error.analytics.disabled` | |
| 3601 | AnalyticsUnavailable | 503 | 是 | `error.analytics.unavailable` | |
| 3700 | FileQuotaExceeded | 403 | 否 | `error.file.quota` | 小程序级文件配额 |
| 3701 | FileTooLargeForPlan | 413 | 否 | `error.file.plan_size` | |
| 3800 | ImDisabled | 404 | 否 | `error.im.disabled` | feature 或套餐关闭 |
| 3801 | ImSessionNotAllowed | 403 | 否 | `error.im.session` | 无 `im.session` scope |
| 3802 | ImQuotaExceeded | 403 | 否 | `error.im.quota` | |
| 3900 | RequestConflict | 409 | 否 | `error.request.conflict` | 幂等键冲突 |
| 3901 | RevisionConflict | 409 | 否 | `error.request.revision` | `details.current_revision` |
| 3902 | SecondApprovalRequired | 202 | 否 | `error.request.second_approval` | 高危动作已登记待第二审批，`details.approval_id` |

## 保留段

| 段 | 用途 |
|---|---|
| 9000–9099 | SDK 客户端本地错误（桥未就绪、能力未声明的本地拦截、离线队列满、存储损坏、绑定线程错误等），不经服务端；定义见 `sdk/ext-bridge-protocol.md` 与 `sdk/mp-sdk-core.md` |
| 9100–9199 | 保留给宿主扩展 |

## 映射到 OAuth 标准 error

| 码 | `error` |
|---|---|
| 3410 / 3418 | `invalid_client` |
| 3411 / 3402 | `invalid_grant` |
| 3412 | `invalid_scope` |
| 3413 | `consent_required`（OIDC） |
| 3417 | `invalid_request` |
| 1005 | `slow_down` |

## 重试类别（客户端 SDK 统一实现）

| 类别 | 码 | 行为 |
|---|---|---|
| R0 不重试 | 所有 4xx 非列出项 | 直接抛 |
| R1 刷新后重放一次 | 1101 | 单飞刷新 |
| R2 退避重试同 key | 1003、1005、3501、3601 | 指数退避，`Retry-After` 优先，最多 3 次，仅带 `request_id` 的 mutation |
| R3 重新读取后重提 | 3901 | 提示用户 |
| R4 等待审批 | 3902 | 轮询 `approval_id` |
