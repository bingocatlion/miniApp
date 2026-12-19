# Spec Delta

## Purpose

让平台运营团队对租户封禁和解封实施可追踪的第二审批。高危动作在另一位受权人员确认后才生效，控制台可按同一审批标识跟踪处理结果。

## ADDED Requirements

### Requirement: 租户禁用和恢复先登记审批
`admin.tenants.suspend` 与 `admin.tenants.unsuspend` MUST 按 ADR-0006 授权 PlatformAdmin 或 PlatformSecurity 并要求二次认证。合法请求创建有效期 24 小时的待审批记录，返回 HTTP 202、3902 与 `details.approval_id`。

#### Scenario: 首次申请封禁
- **WHEN** 受权运营人员通过二次认证后为活跃租户申请封禁
- **THEN** 返回待审批状态与可查询的审批标识，租户状态维持 active，R7 撤销任务尚未产生

#### Scenario: 幂等重试待审批请求
- **WHEN** 同一主体重试相同请求 ID 和负载
- **THEN** 重放首次 202 信封与同一个 `approval_id`，只登记一次审批、通知和审计

### Requirement: 审批列表按运营角色和范围读取
`admin.approvals.list` MUST 只允许 PlatformAdmin、PlatformSecurity 和 PlatformAuditor 访问。结果按授权范围分页，包含 `approval_id`、动作、目标、申请人、原因、时间和状态，用于历史查看与轮询。

#### Scenario: 审核员观察审批状态
- **WHEN** PlatformAuditor 在授权范围内查询待审批或已执行结果
- **THEN** 返回与申请信封一致的 `approval_id` 和当前状态，响应不包含内部执行载荷或密钥

#### Scenario: 不具备查询角色
- **WHEN** 调用者使用不具备该权限的运营角色或其他管理面的凭据
- **THEN** 请求被拒绝且不返回任何审批数据

### Requirement: 不同人员裁决同一审批
`admin.approvals.approve/reject` MUST 按 ADR-0006 授权并要求二次认证。裁决人须为另一位用户，具备相应动作权限且与申请人同级或为 PlatformAdmin。只有未到期的待审批可以裁决，竞争裁决只能取得一个有效结果。

#### Scenario: 本人尝试批准自己的申请
- **WHEN** 申请人提交批准或驳回自己的审批
- **THEN** 服务端拒绝操作，审批保持原状态且业务动作未执行

#### Scenario: 审批到期
- **WHEN** 审批超过 24 小时有效期
- **THEN** 审批不能继续执行，可在列表中观察到过期结果

#### Scenario: 角色范围不足
- **WHEN** PlatformSecurity 对 PlatformAdmin 发起的申请提交裁决
- **THEN** 服务端根据申请人同级规则拒绝该裁决

### Requirement: 租户状态和审批执行同一次提交
合法批准 MUST 在同一次提交中推进审批、更新对应租户状态并保存审计与适用副作用。服务端 SHALL 复核目标状态和申请时的目标修订，执行失败时保留原状态。

#### Scenario: 封禁申请由第二人批准
- **WHEN** 另一位具有该动作权限的运营人员确认仍有效的封禁审批
- **THEN** 审批完成，租户进入 suspended，R7 撤销任务、租户通知和审批执行审计持久化

#### Scenario: 封禁期间和恢复后的清单令牌
- **WHEN** 租户暂停后提交原先有效的清单令牌，再由另一份有效审批恢复租户
- **THEN** 暂停期间分发拒绝请求，恢复后仍有效的原清单令牌可用，R7 已撤销的访问、刷新和设备会话保持撤销

#### Scenario: 审批等待期间目标已改变
- **WHEN** 执行审批前目标的修订已变化，或执行步骤失败
- **THEN** 租户和审批都保持原状态，不留下部分撤销、通知或执行审计
