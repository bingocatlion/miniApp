# mp-review 两级审核引擎

> 权威级别：服务端模块设计（第 4 级）。表 `db/schema.md` §7（`mp_review`）；状态机 `db/state-machines.md` §1（`dev → *_review → approved|rejected`）、§2（`review.state`）；接口 `api/catalog.md` `dev.versions.submit_review/withdraw`、`dev.reviews.get`、`tenant.reviews.*`、`tenant.review_templates.*`、`admin.reviews.*`；错误码 3200–3204、3103。决策 D8（默认 `tenant_then_platform`，抽审 20%）。架构 §G。

## 1. 职责

提审、审核单（每版本每阶段一张）、审核模式解析、平台抽样、领取 / 释放 / 裁决、自审拦截、SLA 与到期升级、审核模板与 checklist、通知。全部 [新]。

## 2. 模块树

```text
mp-review/src/
  mode.rs        resolve_review_mode、sampled()
  submit.rs      SubmitService：submit / withdraw
  ticket.rs      ReviewService：list / get / claim / release / decide
  template.rs    ReviewTemplateService（CRUD、默认模板、checklist 校验）
  sla.rs         review_sla worker（到期标记、领取超时释放、升级通知）
  repository/…   api/{dev,tenant,admin}.rs
```

## 3. 审核模式解析与抽样

```rust
pub enum ReviewMode { PlatformOnly, TenantThenPlatform, TenantOnly }
pub fn resolve_review_mode(plan: &PlanLimits, settings: &TenantSettings) -> ReviewMode {
    settings.review_mode_override.unwrap_or(plan.review_mode)
}
/// 抽样确定性：同一版本无论何时计算结果一致（便于审计与重放）
pub fn sampled(version_id: Uuid, ratio: i32) -> bool {
    if ratio >= 100 { return true; } if ratio <= 0 { return false; }
    let h = xxh64(version_id.as_bytes(), SAMPLE_SEED);   // SAMPLE_SEED 固定常量 0x6d70_7265_7669_6577 ("mpreview")
    (h % 100) < ratio as u64
}
```

- `review_mode_override` 允许"收紧"也允许"放宽"，但放宽到 `tenant_only` 需套餐 `review_mode = tenant_only` 或运营在 `tenant_settings` 上显式授予（服务层校验：override 的严格度 ≥ 套餐，或 `platform_settings.allow_review_relax` 包含该租户）。严格度：`platform_only`（2）> `tenant_then_platform`（1）> `tenant_only`（0）——`platform_only` 视为最严。
- 模式在**提审时**解析并写入 `review.checklist.__mode`（快照），后续租户改模式不影响在审单。
- state-machines §1 的 `hash(version_id) % 100 < ratio` 由上式实现（哈希选 xxh64，与清单分桶同库）。

## 4. 提审 `submit`

`POST /versions/{ver}:submit-review{expected_revision}`（Editor+）：

1. `TenantTx::run`；`SELECT miniapp FOR UPDATE`（同一小程序的审核与发布动作串行化）；`SELECT version FOR UPDATE`。
2. 守卫：`version.state = dev`，否则 `VersionStateInvalid{from, action:"submit_review"}`；`revision` 匹配；同小程序无 `state ∈ {tenant_review, platform_review}` 的版本，否则 `VersionStateInvalid{reason:"another_in_review"}`；`declared_capabilities ⊆ 套餐允许` 否则 `CapabilityNotDeclared`；`scan_report.result ≠ fail`。
3. 模式：`PlatformOnly → stage=platform`；否则 `stage=tenant`。
4. 模板：stage 对应的默认模板（租户级 `review_template(tenant_id, is_default)`，无则平台级 `tenant_id IS NULL`）复制到 `review.checklist`：`{template_id, items:[{key, label_i18n, required, value:null}], __mode}`。
5. `due_at = now + SLA(stage)`（§7）；插入 `review(stage, state=pending)`；`version.state = tenant_review|platform_review`、`submitted_by = actor`、`submitted_at = now`、`revision += 1`。
6. outbox：notify `review.submitted`（stage=tenant → 租户审核员组；platform → 平台复核员组）；analytics `ReviewSubmitted`；search `versions_{tenant}` upsert；审计。

`withdraw`（提交人本人或组织 Admin+）：守卫 `version.state ∈ {tenant_review, platform_review}` 且当前阶段 review `state ∈ {pending, claimed, expired}`；`review.state = withdrawn`、`version.state = dev`；通知已领取的审核员。允许从 `platform_review` 撤回（`platform_only` 模式下版本直接进入平台审核，否则无法撤回）；与 state-machines §1 一致。

## 5. 领取 / 释放 / 裁决

所有动作 `expected_revision`（review 行）+ `SELECT review FOR UPDATE`。租户面只能看到 `stage=tenant`，运营面只能操作 `stage=platform`（运营面跨租户：列表走 `run_system(OpsReadonly)`，写入带目标 `tenant_id` 的 `TenantTx::run`，即 `X-Tenant-Id` 或由 review 行推出）。

`claim`：
1. `state ∈ {pending, expired}` 且（`claimed_by IS NULL` 或 `claimed_by = actor` 或 `claimed_at < now − 2h`）；终态 → `ReviewAlreadyDecided`；`state=claimed` 且他人持有未超时 → `PermissionDenied{reason:"claimed_by_other"}`。到期标记（§7）不清空 `claimed_by/claimed_at`，原领取人可直接重新 claim。
2. 自审预检：`actor = version.submitted_by` → `ReviewerConflict`（3202）。额外规则：审核员是该组织 `developer_member` 的 active 成员时同样拒绝（利益冲突）。
3. `state=claimed, claimed_by, claimed_at`；审计。

`release`：claimer 本人或 TenantAdmin / PlatformAdmin；`claimed → pending`，清空 `claimed_*`。

`decide{decision, reason?, checklist, expected_revision}`：
1. `state = claimed` 否则 `ReviewNotClaimed`（3204）；`decided_by = claimed_by = actor` 否则 `ReviewNotClaimed`；`actor ≠ submitted_by` 否则 `ReviewerConflict`（触发器 `trg_review_no_self` 兜底）。
2. `checklist` 以模板项的 `key` 为键提交答案。服务端校验已保存的模板快照及必填项，只合并答案。驳回原因去除首尾空白后至少 10 字。无效字段返回 `InvalidParams{fields}`，清单字段以 `checklist.<key>` 标识。
3. 写 `state=approved|rejected, decided_by, decided_at, reason, checklist`。
4. 版本推进（同事务，锁 `miniapp` → `version`）：
   - stage=tenant & reject → `version=rejected`。
   - stage=tenant & approve：模式 `TenantOnly` → `approved`；`TenantThenPlatform`：`s = sampled(version_id, plan.platform_sample_ratio)`；`s` → 新建 `review(stage=platform, sampled=true, due_at)`，`version=platform_review`；否则 `approved`，`approved_at=now`。
   - stage=platform & approve → `approved`；reject → `rejected`。
5. `approved` 时：把 `version.declared_capabilities/scopes` 中经 `tenant.apps.capabilities.decide` 已批的部分保持不变；未批部分保留为待批（发布门禁 `capabilities_approved` 会拦截）。
6. outbox：webhook `review.decided{version_ref, stage, decision, reason}`（对两个环境的 oauth_client，按订阅）；notify 提交人 + 组织 Admin；平台 stage 新建时 notify 平台复核员组；analytics `ReviewDecided{stage, decision, duration_secs = decided_at − created_at}`；search `versions_` upsert；审计。

租户审核员在当前域名的 `POST /api/v1/tenant/reviews/{id}:decide` 提交裁决。请求携带本次操作的 UUIDv7 `X-Request-Id`，例如 `{"decision":"approve","checklist":{"privacy_policy_present":true},"expected_revision":4}`。成功响应包含 `review_id`、审核修订 `revision`、`review_state`、`version_id`、`version_state` 和可空的 `platform_review_id`。相同请求 ID 和内容返回已提交的结果，权限和领取人校验在读取幂等回执前执行。

## 6. 审核模板

`review_template(tenant_id NULL=平台, name, checklist jsonb, is_default)`；`checklist = {items:[{key:^[a-z_]{2,32}$, label_i18n:{locale:text}, required:bool, kind:"bool"|"text"|"choice", choices?}]}`，≤ 50 项。每租户每 stage 恰一个 default（服务层保证；模板加 `stage` 键存于 checklist 根）。平台内置默认项：`content_compliance`、`privacy_policy_present`、`scope_purpose_reasonable`、`no_external_payment`、`scan_warnings_reviewed`。

## 7. SLA 与到期 worker

- SLA 默认：tenant 48h、platform 24h（`platform_settings.review_sla_hours{tenant,platform}`，只由运营设置；v1 租户不可自定义）。
- `review_sla` worker（`mp-server.md` §8，interval 60s，批 1000）：
  1. `state IN (pending, claimed) AND due_at < now` → `state=expired`（标记，版本状态不变，仍可 claim/decide，state-machines §2）；notify `review.overdue` 给 TenantAdmin / PlatformAdmin（升级），每单只发一次（checklist 根写 `__escalated_at`）。
  2. `state=claimed AND claimed_at < now − 2h` → 释放为 `pending`（或 `expired` 若已过 due），notify 原领取人。
  3. 到期前 4h 提醒（`__reminded_at`）。
- `expired` 的单裁决时：decide 逻辑同 `claimed`，需先 claim（`expired → claimed`）。

## 8. 查询

`tenant.reviews.list?state&stage=tenant`：索引 `ix_review_queue(tenant_id, stage, state, due_at)`，默认排序 `due_at ASC`；返回 `{review_ref, app{app_id,name,icon}, version_name, submitted_by, due_at, sampled, claimed_by}`。`dev.reviews.get`：两级结果与原因（不暴露审核员身份，只给 `stage`、`decision`、`reason`、`decided_at`）。

## 9. 通知映射

| 事件 | 收件人 | 渠道 |
|---|---|---|
| `review.submitted(tenant)` | 租户内 `tenant_reviewer`、`tenant_admin` | 站内 + 邮件（汇总，每 15 分钟） |
| `review.submitted(platform)` | `platform_reviewer` | 站内 |
| `review.decided` | 提交人、组织 Admin+ | 站内 + 邮件；webhook |
| `review.overdue` | TenantAdmin / PlatformAdmin | 站内 + 邮件 |

## 10. 配置

`REVIEW_SAMPLE_SEED`（固定常量，禁止运行期改动）、`REVIEW_CLAIM_TIMEOUT_MINUTES`（120）、`REVIEW_SLA_HOURS_TENANT/PLATFORM`（48/24）、`REVIEW_REMIND_BEFORE_HOURS`（4）。

## 11. 指标

`mp_review_pending{stage}`、`mp_review_age_seconds{stage,decision}`（直方图）、`mp_review_sla_breaches_total{stage}`（名称以 `ops/observability.md` §3 为准）、`mp_review_sampled_ratio`（实际抽样比，用于校验）。

## 12. 测试点

| 层 | 用例 |
|---|---|
| L0 | `sampled`：ratio 0/100 边界；10 万随机 uuid 实测比例 20% ± 0.5%；同 id 稳定 |
| L0 | `resolve_review_mode`：override 优先；放宽未授权被拒 |
| L1 | `trg_review_no_self`：绕过服务层直接 UPDATE decided_by=submitted_by 被拒；`UNIQUE(version_id, stage)` 阻止重复建单 |
| L2 | 三种模式全路径；`tenant_then_platform` 未抽中直接 `approved`；同小程序第二个版本提审被拒 |
| L2 | claim 冲突：两人并发 claim 仅一人成功；2h 后他人可抢；未 claim decide → 3204；自审 → 3202 |
| L2 | SLA：时间推进后 `expired` 标记、升级通知仅一次、expired 单仍可裁决 |

## 13. 核心结构体与事务边界

```rust
pub struct Review { pub id: Uuid, pub tenant_id: Uuid, pub version_id: Uuid, pub stage: Stage, pub sampled: bool,
    pub state: ReviewState, pub claimed_by: Option<i64>, pub claimed_at: Option<DateTime<Utc>>,
    pub decided_by: Option<i64>, pub decided_at: Option<DateTime<Utc>>, pub reason: Option<String>,
    pub checklist: Checklist, pub due_at: DateTime<Utc>, pub revision: i64 }
pub enum Stage { Tenant, Platform }
pub enum ReviewState { Pending, Claimed, Approved, Rejected, Withdrawn, Expired }
pub enum Decision { Approve, Reject }
pub struct DecideReq { pub decision: Decision, pub reason: Option<String>, pub checklist: BTreeMap<String, serde_json::Value>, pub expected_revision: i64 }
impl ReviewService {
    pub async fn claim(&self, ctx: &TenantContext, actor: i64, review_id: Uuid, expected_revision: i64) -> Result<Review, ErrorCode>;
    pub async fn release(&self, ctx: &TenantContext, actor: i64, review_id: Uuid) -> Result<Review, ErrorCode>;
    pub async fn decide(&self, ctx: &TenantContext, actor: i64, review_id: Uuid, req: DecideReq) -> Result<DecideOutcome, ErrorCode>;
}
pub enum DecideOutcome { VersionApproved, VersionRejected, EscalatedToPlatform { platform_review_id: Uuid } }
```

| 动作 | 事务内锁序 | 同事务写入 |
|---|---|---|
| submit | miniapp → version | review、version、search_outbox、analytics_outbox、notify 队列、audit_log |
| claim / release | review | review、audit_log |
| decide | miniapp → version → review | review、（新 platform review）、version、webhook_delivery、notify、analytics_outbox、search_outbox、audit_log |
| withdraw | miniapp → version → review | review、version、notify、audit_log |
| sla tick | review（SKIP LOCKED 批） | review、notify |

锁序与 `mp-release` 一致（miniapp 行最先），避免提审 / 裁决 / 发布之间死锁。

## 14. 失败模式

- 通知投递失败不回滚裁决（通知走 outbox）。
- 平台复核员不足导致积压：`mp_review_pending{stage=platform}` 告警；运营可临时把 `platform_sample_ratio` 下调（只影响新提审）。
- 版本在审期间小程序被挂起：裁决仍可进行，发布门禁 `tenant_active` 拦截后续发布。
