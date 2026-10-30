# mp-release 发布槽、灰度、回滚与上下架

> 权威级别：服务端模块设计（第 4 级）。表 `db/schema.md` §8（`mp_release`）；状态机 `db/state-machines.md` §1（`approved → gray|online → superseded|rolled_back|offline`）、§3（`listing`）、§4（发布门禁）、§8（审批）；接口 `api/catalog.md` `dev.releases.*`、`dev.apps.delist/relist`、`dev.apps.host_bindings.*`、`tenant.host_bindings.*`、`tenant.apps.force_offline/restore`、`admin.apps.force_offline/restore`；错误码 3003、3300–3303、3902。架构 §G、§H、§Z。全部 [新]。

## 1. 职责

宿主绑定（小程序 ↔ 宿主 App 上架白名单）、release 双槽（`stable` / `candidate`）、`version_code` 铸造、发布门禁、灰度放量、回滚、开发者下架 / 租户与平台强制下架 / 恢复、`release_event` 日志、清单缓存失效、搜索 / 分析 / webhook outbox 发射。

## 2. 模块树

```text
mp-release/src/
  binding.rs     HostBindingService：request / decide / revoke
  gate.rs        ReleaseGates：check_all(ctx, app, version) -> Vec<GateFailure>
  release.rs     ReleaseService：create / rollout / rollback / list
  listing.rs     ListingService：delist / relist / force_offline / restore
  cache.rs       ManifestCacheInvalidator
  events.rs      ReleaseEventWriter（release_event + 三类 outbox）
  repository/…   api/{dev,tenant,admin}.rs
```

## 3. 核心类型

```rust
pub enum Slot { Stable, Candidate }
pub struct Release { pub id: Uuid, pub tenant_id: Uuid, pub miniapp_id: Uuid, pub version_id: Uuid, pub version_code: i64,
    pub slot: Slot, pub ratio: i32, pub state: ReleaseState /* active|superseded|rolled_back */,
    pub created_by: i64, pub rolled_back_from: Option<Uuid>, pub note: Option<String> }
pub enum ReleaseEventKind { Create, Rollout, Full, Rollback, Delist, Relist, ForceOffline, Restore }
pub struct GateFailure { pub gate: &'static str, pub detail: serde_json::Value }
```

## 4. 宿主绑定

- `dev.apps.host_bindings.request{host_ref}`（Admin+）：宿主属本租户且 `active`；`miniapp_host_binding(state=requested)`；已 `rejected/revoked` 的可重新申请（回到 `requested`）；notify TenantHostAdmin（该宿主的管理员）。
- `tenant.host_bindings.decide{decision, reason?}`（TenantHostAdmin 仅限自己管理的宿主，或 TenantAdmin）：`approved` / `rejected`；approve 时若小程序已有活动 release → 清单缓存失效该宿主 + search outbox（`host_app_ids` 字段变化）。
- 撤销（`DELETE` 或宿主 suspend）：`revoked`，同上失效。

## 5. 发布门禁（state-machines §4）

`ReleaseGates::check_all` 在 `miniapp FOR UPDATE` 之后、写入之前执行，**全部计算**后一次返回所有失败项：

| gate | 实现 |
|---|---|
| `version_approved` | create：`version.state = approved`；rollout：目标 release 的 version `gray` |
| `host_binding` | `EXISTS miniapp_host_binding WHERE state='approved'`；失败时整体错误码改为 `MiniAppHostNotBound`（3003）且 `details.gates` 仍列全部 |
| `listing_allowed` | `listing ∉ {tenant_offline, platform_offline}` |
| `tenant_active` | 租户、`developer_org`、`miniapp` 均 `active` |
| `capabilities_approved` | `declared_capabilities ⊆ miniapp.capabilities` 且 `declared_scopes ⊆ approved_scopes` |
| `min_dimina` | `miniapp.min_dimina_version` 为空或合法 semver |
| `package_integrity` | `StorageBackend::get_metadata` 的 size 与库一致；sha256：S3 对象元数据 `x-amz-meta-sha256`（上传时写入）比对，本地后端重新计算（≤ 100MB 可接受） |
| `quota` | `quota_usage.storage_bytes ≤ storage_quota_gb` |

失败 → `ReleaseGateFailed`（3300），`details.gates=[{gate, detail}]`。

## 6. version_code 铸造

- `release.version_code DEFAULT nextval('mp_release.version_code_seq')`（schema §8，START 1000）；插入即铸造，**全局**单调（跨租户共享序列，保证同一小程序的号严格递增，dimina 只比较大小）。
- 序列不回滚（事务失败会留空洞），这是可接受的：dimina 只要求单调。
- 每次 create / rollback 都铸新号；rollout 不铸号（同一 release 行改 ratio）；candidate 升 stable（ratio=100）**不铸号**：沿用 candidate 的 version_code（终端已有该号的设备不会重复下载）。

## 7. 发布 `create`

`POST /apps/{app}/releases{version_ref, ratio, note?, expected_revision}`（Admin+）：

1. `TenantTx::run`；锁 `miniapp FOR UPDATE`；`expected_revision` 对 `miniapp.revision`。
2. `ratio` 为 1–100 整数，否则 `RolloutRatioInvalid`（3303）。
3. 门禁 §5。
4. 读当前活动槽 `S = stable`、`C = candidate`（`ux_release_slot` 保证每槽至多一个 active）。
5. ratio < 100（灰度）：
   - 若 `C` 存在：`C.state = superseded`，其版本 `gray → superseded`（新灰度替换旧灰度；state-machines "无活动 candidate 槽或 ratio ≥ 当前" 的解释：新 ratio < `C.ratio` 时拒绝 `RolloutRatioInvalid`，防止意外缩量）。
   - 插入 `release(slot=candidate, ratio)`；`version.state = gray`。
6. ratio = 100（全量）：
   - `S` 存在 → `S.state = superseded`，其版本 `online → superseded`；`C` 存在 → `C.state = superseded`，版本 `gray → superseded`。
   - 插入 `release(slot=stable, ratio=100)`；`version.state = online`；`listing: unlisted → listed`（首次）。
7. `miniapp.revision += 1`；`release_event(kind=create|full, payload{version_code, ratio, version_ref})`；审计。
8. outbox（同事务）：search `miniapps_{tenant}` upsert（`version_name`、`listing`）；analytics `ReleaseCreated{tenant_id, app_id, version_code, ratio}`；webhook `release.published{version_name, version_code, ratio}`；notify 组织成员。
9. 提交后：`ManifestCacheInvalidator::invalidate(tenant, app)`（§11）。

## 8. 放量 `rollout`

`POST /releases/{rel}:rollout{ratio}`：锁 miniapp；目标 release 必须 `slot=candidate, state=active`；`ratio > 当前 ratio` 且 ≤ 100，否则 `RolloutRatioInvalid`（相等视为幂等成功）。

- ratio < 100：更新 `ratio`；`release_event(rollout{from,to})`。
- ratio = 100（升级为稳定）：旧 `S` → `superseded`（版本 → `superseded`）；candidate 行 `slot = stable, ratio = 100`（由于 `ux_release_slot` 部分唯一索引，需先把旧 S 置 superseded 再改 slot，同事务顺序执行）；版本 `gray → online`；`listing` 首次 → `listed`；`release_event(full)`；webhook `release.published{ratio:100}`。
- 门禁在 rollout 时重新检查（`version_approved` 以 gray 判定）。

分桶一致性：灰度分桶 `xxh64(device_hash ‖ miniapp_id) % 100 < ratio`（`mp-dist.md` §4），ratio 只增，已命中 candidate 的设备在放量后仍命中（单调子集），避免设备在两版间来回切换。

## 9. 回滚 `rollback`

`POST /apps/{app}/releases:rollback{to_version_ref?}`：

1. 锁 miniapp；当前状态必须有活动 `S` 或 `C`。
2. 目标版本：给定 `to_version_ref` → 必须是本小程序 `state ∈ {superseded, online}` 且包对象仍存在；未给定 → 若有 `C`：目标 = 当前 `S` 的版本（撤销灰度）；否则目标 = 最近一个 `superseded` 且曾 `online` 的版本（按 `release.created_at DESC` 查 `slot=stable, state=superseded`）。无目标 → `ReleaseGateFailed{gates:[{gate:"rollback_target"}]}`。
3. 门禁子集：`package_integrity`、`listing_allowed`、`tenant_active`（回滚是止损操作，不检查 `capabilities_approved`、`quota`）。
4. 当前 `C`（若有）→ `rolled_back`，版本 `gray → rolled_back`；当前 `S` → `rolled_back`（若目标不是它本身），版本 `online → rolled_back`。
5. 插入新 `release(slot=stable, ratio=100, version_id=目标, rolled_back_from=原 S 或 C 的 id)` → **新 version_code**（dimina 只升不降）；目标版本 `state = online`（从 superseded 复活）。
6. `release_event(rollback{from_release, to_version, new_version_code})`；webhook `release.rolled_back`；search / analytics outbox；清单缓存失效。

"只撤灰度"（仅 `C` 被回滚、目标是当前 `S` 的版本）同样走第 5 步：原 `S` 置 `superseded`，为同一版本重建 stable release 并铸**新号**。理由：已命中 candidate 的设备持有 `C.version_code`，若 stable 仍用旧号（< `C.version_code`），dimina 不降级，这些设备会停留在 candidate 包；新号保证 `new_code > C.version_code`，所有设备都回到目标包。

## 10. 上下架

| 动作 | 守卫 | 写入 |
|---|---|---|
| `dev.apps.delist{reason}` | Admin+；`listing = listed` | `listing=delisted`；活动 release 的版本 → `offline`（release 行保持 active，便于 relist） |
| `dev.apps.relist` | `listing = delisted` | `listing=listed`；版本 `offline → online|gray`（按 slot） |
| `tenant.apps.force_offline{reason}` | TenantAdmin；`listing ∈ {listed, delisted}`；`reason` 必填 | `listing=tenant_offline, listing_reason`；版本 → `offline` |
| `tenant.apps.restore` | `listing = tenant_offline` | `listing=listed` |
| `admin.apps.force_offline{reason}` | PlatformSecurity 直接；PlatformAdmin 需第二审批：写 `mp_audit.approval(action='app.force_offline', payload, expires_at=now+24h)`，返回 202 `SecondApprovalRequired{approval_id}`；审批人 `admin.approvals.approve` 后系统以审批人身份执行（幂等：`approval.state=executed` 后重复执行无效） | `listing=platform_offline`；版本 → `offline` |
| `admin.apps.restore` | PlatformAdmin；`listing = platform_offline` | `listing=listed`（租户不能解除平台下架） |

每个动作：`release_event(delist|relist|force_offline|restore)`；webhook `app.listing_changed{listing, reason}`；search upsert（`listing` 字段，下架后终端搜索过滤）；清单缓存失效；通知组织 Owner/Admin（强制下架同时通知 TenantAdmin）。

强制执行点：dimina 在清单失败时会继续运行本地包（R27），所以下架的终端效果由 `dist.launch.check` 保证（`mp-dist.md` §4.2）：`delisted` → `allowed=false, action='keep'`；`tenant_offline` / `platform_offline` → `allowed=false, action='uninstall'`。清单同时返回 `MiniAppDelisted`（非 2xx）阻止新安装与更新。

## 11. 清单缓存失效

清单响应 `no-store`（不允许 CDN 缓存），但服务端有进程内 + Redis 两级"发布快照"缓存（`mp-dist.md` §5）：键 `mp:{tenant}:manifest:{miniapp_id}` 存 `{stable, candidate, listing, state, min_dimina, i18n_names, host_ids, snap_rev}`。

失效：提交后 `DEL` Redis 键 + 发布 `PUBLISH mp:manifest:inval {tenant, miniapp_id}`（各实例清进程内 moka）；租户级事件（租户 suspend / unsuspend、宿主 App suspend）对该租户全部小程序逐个失效；`launch.check` 与清单读同一快照；Redis 不可用时依赖进程内 TTL 10s 自然过期（最坏 10s 延迟，可接受）。失效在事务提交**之后**执行；若提交成功而失效失败，记录 `mp_manifest_invalidation_failed_total` 并依靠 TTL。

## 12. outbox 事件汇总

| 动作 | search | analytics | webhook | notify |
|---|---|---|---|---|
| create(gray/full) | miniapps upsert | `ReleaseCreated` | `release.published` | 组织 |
| rollout / full | miniapps upsert（full 时） | `ReleaseRollout` | `release.published`（ratio=100 时） | — |
| rollback | miniapps upsert | `ReleaseRolledBack` | `release.rolled_back` | 组织 + TenantAdmin |
| delist/relist/force_offline/restore | miniapps upsert | `ListingChanged` | `app.listing_changed` | 组织（+ 租户） |

## 13. 并发与事务

- 锁序：`miniapp`（FOR UPDATE）→ `miniapp_version` → `release` → `miniapp_host_binding`（读）。与 `mp-review` 一致。
- `ux_release_slot` 部分唯一索引兜底；违反时（理论上不应发生）返回 `RevisionConflict`。
- 所有动作幂等（`request_id`）。

## 14. 配置

`MANIFEST_CACHE_LOCAL_TTL_SECS`（10）、`MANIFEST_CACHE_REDIS_TTL_SECS`（300）、`APPROVAL_TTL_HOURS`（24）、`PACKAGE_SHA_RECHECK_MAX_MB`（100）。

## 15. 指标

`mp_release_total{kind}`、`mp_release_gate_failed_total{gate}`、`mp_release_rollback_total`、`mp_manifest_invalidation_failed_total`、`mp_listing_state{listing}`。

## 16. 测试点

| 层 | 用例 |
|---|---|
| L0 | 回滚目标选择：有 C / 无 C / 指定版本 / 无可用目标；新号 > 所有现存号 |
| L0 | rollout ratio 校验：降低、相等（幂等）、> 100 |
| L1 | `ux_release_slot`：并发两次 create 只有一个成功（另一个在 miniapp 锁上排队后因状态变化失败或替换） |
| L1 | version_code 序列跨租户单调；事务回滚产生空洞不影响单调 |
| L2 | gray 10% → 50% → 100%：同一设备在 10% 命中 candidate 后 50%、100% 仍命中；100% 后 stable 号 = candidate 号 |
| L2 | 只撤灰度场景：命中 candidate 的设备回滚后拿到更高号的 stable 包 |
| L2 | 平台强制下架：Admin 发起 → 202 + approval；同一人审批被拒；他人审批后清单 `MiniAppDelisted`，webhook 发出；租户 restore 被拒 |
| L2 | 门禁：无宿主绑定 → 3003 且 `details.gates` 含全部失败项 |
