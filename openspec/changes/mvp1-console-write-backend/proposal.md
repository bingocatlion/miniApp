# Proposal

## Why

F8 11.4 已验证真实的控制台认证与刷新，CS-08 仍缺小程序更新、租户审核裁决和运营第二审批的服务端实现。MVP1 的业务页面也依赖这些写入口。

## What Changes

- 交付 `dev.apps.update` 与 `tenant.reviews.decide`。在授权后检查 `expected_revision`，返回带当前修订号的 3901，成功变更与审计、幂等记录和适用的 outbox 同事务提交。
- 交付 `admin.tenants.suspend/unsuspend` 与 `admin.approvals.list/approve/reject`。申请返回 202 和 3902，另一位受权运营人员可以批准并执行，或驳回。租户封禁联动 R7 撤销链。
- 为敏感写入接入当前会话约束的 TOTP 二次验证。保留登录挑战、登记和恢复码已有契约。
- 以真实 `mp-server`、本地 Docker PostgreSQL 与 Redis 执行三个管理面、两种 SDK 引擎的合同测试，归档包含真实 3901、3902 和审批查询的 F8 矩阵。

## Capabilities

### New Capabilities

- `developer/app-metadata-write` — 开发者小程序元数据更新及修订控制。
- `review/tenant-review-decision` — 租户审核裁决、版本状态及事务副作用。
- `identity/console-step-up` — 控制台敏感操作的会话内二次认证。
- `operations/platform-approvals` — 平台第二审批申请、读取、裁决与租户状态执行。

### Modified Capabilities

无。

## Impact

涉及 `mp-server` 的控制台鉴权、租户事务、幂等回放、业务仓储和审计。HTTP 契约沿用现有 catalog 路径。开发者元数据更新补齐服务详设已有的 `expected_revision` 声明，并重新生成 SDK。F8 11.4 及 MVP1 审核工作台和最小审批页使用相同后端入口。
