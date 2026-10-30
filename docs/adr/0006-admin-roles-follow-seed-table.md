---
status: accepted
date: 2026-10-30
contracts: [api/catalog.md]
changes: [f1-engineering-foundation]
---
# ADR-0006 运营面角色以鉴权设计的角色种子表为准

## 背景

f1 生成 `permissions.json` 时，`api/catalog.md` §5 的“角色”列与 `security/authn-authz.md` §6 的平台角色种子表在 9 个方法上不一致。例如种子表与 `db/state-machines.md` §5 都允许 PlatformSecurity 封禁 / 解封租户，catalog 只写了 PlatformAdmin；种子表允许 PlatformReviewer 查看小程序，catalog 没有。2026-10-30 用户决定以种子表为准。

## 决定

1. 运营面方法的角色以 `security/authn-authz.md` §6 种子表为准，修订 catalog §5 角色列。PlatformAdmin 拥有全部运营方法，保持不变。
2. 种子表只列“动作”，未列执行动作必需的“读”。为使授权可用，补齐以下只读访问（种子表的执行者需要先找到对象）：PlatformSecurity 读 `admin.apps.list/get`（执行强制下架、挂起、恢复）、`admin.developer_orgs.list`（执行封禁 / 解封）。
3. 种子表编写晚于的方法保留 catalog 原值：`admin.realtime.credentials.issue`（P7 新增）为 PlatformReviewer / PlatformAdmin，第二审批。
4. 共用一个角色单元格而角色不同的行拆分为多行：`admin.tenants.*`、`admin.apps.*`、`admin.approvals.*`。
5. 结果：
   - `admin.tenants.suspend/unsuspend`：PlatformAdmin / Security，第二审批（state-machines §5）。
   - `admin.apps.list/get`：PlatformAdmin / Reviewer / Security。
   - `admin.approvals.list`：PlatformAdmin / Security / Auditor；`admin.approvals.approve/reject`：PlatformAdmin / Security，且 `approved_by ≠ requested_by`。

## 后果

运营面授权与种子表、状态机一致。种子表本身同步补上第 2 条的只读访问，避免两份文档再次分叉。

## 影响的契约文件

`docs/detailed-design/api/catalog.md` §5（3 行拆为 7 行）；`docs/detailed-design/security/authn-authz.md` §6（补只读访问）。
