# 状态机

> 每个转换：`from → to`、触发动作（API）、执行者、守卫、副作用（同事务）、outbox 事件。违反守卫返回 `VersionStateInvalid`（3103）或对象对应码。所有转换写 `audit_log`，并 `revision += 1`。

## 1. 版本 `miniapp_version.state`

| from | 动作 | to | 执行者 | 守卫 | 副作用 |
|---|---|---|---|---|---|
| — | `POST /dev/apps/{appId}/versions` | `uploaded` → `validating` | DevEditor+ | 小程序 `active` 或 `draft`；配额 `max_miniapps`、包大小 | 存包、建 `package_artifact`；入队校验任务 |
| `validating` | 校验任务 | `dev` / `invalid` | 系统 | 结构、appId、大小、静态扫描 | `scan_report`；失败写 `details.violations`；通知上传者 |
| `dev` | `:submit-review` | `tenant_review` 或 `platform_review` | DevEditor+ | 无其他版本处于 `*_review`（同一小程序同时只允许一个在审）；`declared_capabilities ⊆ 套餐允许`；`review_mode`：`platform_only` → `platform_review`，否则 `tenant_review` | 建 `review(stage)`，`due_at = now + sla`；事件 `review.submitted` |
| `tenant_review` / `platform_review` | `:withdraw` | `dev` | 提交人或 DevAdmin+ | 当前阶段 review 未 decided | 当前阶段 review → `withdrawn` |
| `tenant_review` | 租户 `:decide reject` | `rejected` | TenantReviewer/TenantAdmin | `decided_by ≠ submitted_by`；已 `claimed` | review → `rejected`；通知；Webhook `review.decided` |
| `tenant_review` | 租户 `:decide approve` | `platform_review` 或 `approved` | 同上 | `review_mode=tenant_then_platform` 且（`sampled` 或 `platform_sample_ratio=100`）→ `platform_review`；否则 `approved` | 抽样：`hash(version_id) % 100 < ratio` 决定 `sampled`；建平台 review 或 `approved_at=now` |
| `platform_review` | 平台 `:decide approve/reject` | `approved` / `rejected` | PlatformReviewer/Admin | 非本人；已 claimed | 同上 |
| `*_review` | 到期任务 | 不变 | 系统 | `due_at` 过 | review `expired` 标记并升级通知；状态不变（人工处理） |
| `rejected` | — | 终态 | — | 新版本重新上传 | — |
| `approved` | `POST releases:create ratio<100` | `gray` | DevAdmin+ | 发布门禁（§4）；无活动 `candidate` 槽或 ratio ≥ 当前 | 铸 `version_code`，建 `release(slot=candidate, ratio)`；清单缓存失效；搜索 outbox；事件 `release.created` |
| `approved` | `releases:create ratio=100` | `online` | DevAdmin+ | 门禁 | 建 `release(stable)`；旧 stable → `superseded`，其版本 → `superseded`；`listing: unlisted → listed`（首次）；搜索与分析 outbox |
| `gray` | `:rollout ratio` | `gray`（ratio↑）/ `online`（=100） | DevAdmin+ | 新 ratio ≥ 旧 ratio，否则 `RolloutRatioInvalid` | 更新 release；=100 时 candidate 升为 stable，旧 stable `superseded` |
| `gray` / `online` | `:rollback` | `rolled_back` | DevAdmin+ | 存在上一个 `superseded` 或 stable 版本 | 用目标版本包铸**新** `version_code` 建新 stable release（`rolled_back_from`）；当前 release `rolled_back`；candidate 清空 |
| `online` | 新版本全量 | `superseded` | 系统 | — | — |
| `online` / `gray` | `:delist` / 租户 `:force-offline` / 平台 `:force-offline` | `offline` | DevAdmin+ / TenantAdmin / PlatformAdmin+Security | 平台强制需 `approval` | `listing` 置对应值；release 保留但清单返回 `MiniAppDelisted`；事件 |
| `offline` | `:relist` / `:restore` | `online` | 对应下架方或更高 | 下架原因已解除 | `listing=listed` |

并发：同一小程序的发布 / 回滚 / 上下架动作串行化，用 `SELECT … FOR UPDATE` 锁 `miniapp` 行。

## 2. 审核单 `review.state`

| from | 动作 | to | 守卫 |
|---|---|---|---|
| `pending` | `:claim` | `claimed` | 同租户（或平台）审核角色；未被他人 claim（`claimed_by IS NULL` 或超时 2h 释放） |
| `claimed` | `:release` | `pending` | claimer 本人或 Admin |
| `claimed` | `:decide` | `approved` / `rejected` | `decided_by = claimed_by`；`decided_by ≠ version.submitted_by`；`checklist` 必填项齐 |
| `pending` / `claimed` | 版本 `:withdraw` | `withdrawn` | — |
| `pending` / `claimed` | 到期 | `expired`（标记，仍可裁决） | `due_at < now` |

终态 `approved` / `rejected` / `withdrawn` 不可改；再审建新版本。

## 3. 小程序 `miniapp.state` 与 `listing`

| 对象 | from | 动作 | to | 执行者 | 守卫 / 副作用 |
|---|---|---|---|---|---|
| state | — | `POST /dev/apps` | `draft` | DevEditor+ | 配额 `max_miniapps`；生成 `app_id`、`app_secret`（明文一次） |
| state | `draft` | 首个版本 `dev` | `active` | 系统 | — |
| state | `active` | 租户 / 平台 `:suspend` | `suspended` | TenantAdmin / Security | 所有清单返回 `MiniAppSuspended`；OAuth 客户端 token 全部吊销；事件 |
| state | `suspended` | `:unsuspend` | `active` | 同上 | — |
| state | `active`/`suspended` | `DELETE` | `tombstoned` | DevOwner | 无活动 release 或已下架；30 天后物理删除 |
| listing | `unlisted` | 首次全量发布 | `listed` | 系统 | — |
| listing | `listed` | `:delist` | `delisted` | DevAdmin+ | 版本 → `offline` |
| listing | `listed`/`delisted` | 租户 `:force-offline` | `tenant_offline` | TenantAdmin | 版本 → `offline`；`listing_reason` 必填 |
| listing | 任意 | 平台 `:force-offline` | `platform_offline` | PlatformAdmin（第二审批）/ Security | 高危：`approval` |
| listing | `delisted` | `:relist` | `listed` | DevAdmin+ | — |
| listing | `tenant_offline` | 租户 `:restore` | `listed` | TenantAdmin | — |
| listing | `platform_offline` | 平台 `:restore` | `listed` | PlatformAdmin | 租户不能解除平台下架 |

## 4. 发布门禁（`releases:create` / `:rollout` 前全部通过，否则 `ReleaseGateFailed` 并列出 `details.gates[]`）

| 门禁 | 检查 |
|---|---|
| `version_approved` | 版本 `approved`（或 gray/online 的 rollout） |
| `host_binding` | 至少一个 `miniapp_host_binding.state=approved`，否则 `MiniAppHostNotBound` |
| `listing_allowed` | `listing ∉ {tenant_offline, platform_offline}` |
| `tenant_active` | 租户、组织、小程序均 `active` |
| `capabilities_approved` | `version.declared_capabilities ⊆ miniapp.capabilities`，`declared_scopes ⊆ approved_scopes` |
| `min_dimina` | `min_dimina_version` 合法 semver |
| `package_integrity` | 对象存储 HEAD 校验 `sha256` 与大小 |
| `quota` | 租户 `storage_quota_gb` 未超 |

## 5. 租户 `tenants.state`

`pending`（申请通过已建，Owner 未激活）→ `active` → `suspended`（Security / Admin 第二审批；所有面 `TenantSuspended`；分发清单 503 → 改为 `MiniAppDelisted`，避免宿主报错刷屏）→ `active`；`active` → `tombstoned`（TenantOwner 调 `tenant.tombstone.request` 生成审批 + 平台双人审批；90 天保留）。

## 6. 宿主 App 密钥 `host_app_key.state`

`active` → `rotating`（新 key 创建时自动；7 天）→ `revoked`；`active` → `revoked`（立即，Security）。签名校验接受 `active` 与 `rotating`。

## 7. OAuth 授权码与 token

| 对象 | 转换 |
|---|---|
| `authorization_code` | `issued` → `consumed`（一次；第二次 → `OAuthInvalidGrant` 且吊销由其产生的 token 族，SEQ-01 防重放）；60s 后 `expired` |
| `refresh_family` | `active`（generation n）→ 刷新：新 refresh generation n+1，旧标 `used_at` → 重用旧 generation → 整族 `revoked(reason=reuse)` + Webhook `authorization.revoked(reason=refresh_reuse)` |
| `consent` | 授权 → `granted`；用户撤销 / 小程序 suspended / 用户删除 / 租户禁用 scope → `revoked_at` 置值 → 该 (user, miniapp) 全部 `access_token.revoked_at`、`refresh_family.revoked` |
| `device_key` | `active` → `revoked`（宿主会话失效上报、用户换号、风控） → 该设备全部 family 吊销 |
| `signing_key` | `next` → `current`（激活；JWKS 同时发布 next+current）→ `retired`（保留 7 天验签） |

## 8. 审批 `approval.state`

`pending` → `approved`（`approved_by ≠ requested_by`，角色符合）→ `executed`（系统执行原动作，幂等）；`pending` → `rejected` / `expired`（24h）。高危动作清单：平台强制下架、封禁租户、封禁开发者组织（跨租户）、租户 tombstone、签名密钥紧急轮换、分析后端切换。

## 9. 文件上传会话 `upload_session.state`

`open` → `completed`（所有分片齐且 sha256 一致 → `files` 行、配额累加）/ `aborted`（客户端）/ `expired`（24h，worker 调 S3 abort multipart）。
