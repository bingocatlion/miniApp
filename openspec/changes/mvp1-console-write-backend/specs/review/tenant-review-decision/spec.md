# Spec Delta

## Purpose

让当前领取审核单的租户审核员提交有修订约束的裁决，并让审核单、版本状态及后续通知随着一次审核结果一致地推进。

## ADDED Requirements

### Requirement: 租户审核裁决的授权和修订
`tenant.reviews.decide` MUST 只接受当前租户 `tenant` 阶段审核单的合法裁决。调用者须具备 catalog 权限，持有审核单，并且与提交人不同。服务端 MUST 校验必填清单、拒绝原因和 `expected_revision`。

#### Scenario: 审核员提交过期修订
- **WHEN** 当前领取人提交的 `expected_revision` 已过期
- **THEN** 返回 3901 与 `details.current_revision`，审核单、版本和 outbox 维持原状态

#### Scenario: 查看不到的审核单
- **WHEN** 调用者尝试处理其他租户或平台复核阶段的审核单
- **THEN** 请求被拒绝且响应不包含目标修订号

#### Scenario: 无效裁决
- **WHEN** 调用者不是当前领取人、是版本提交人，或裁决未满足审核清单与拒绝原因要求
- **THEN** 按审核详设返回 3204、3202 或 1001

### Requirement: 裁决与版本推进的原子性
审核裁决 MUST 与版本推进、审核审计、幂等结果及适用的通知、Webhook、分析和搜索 outbox 一并提交。版本状态沿用租户审核及抽审模式的已定义规则。

#### Scenario: 单级审核通过或拒绝
- **WHEN** `tenant_only` 租户的领取人提交合法裁决
- **THEN** 审核单与版本同事务进入相应的通过或拒绝状态

#### Scenario: 需要平台复核
- **WHEN** 已配置租户后平台模式的版本命中抽审且租户审核通过
- **THEN** 同一次提交创建平台待审单并把版本推进到 `platform_review`

#### Scenario: 写入副作用失败后重试
- **WHEN** 审计或必要的 outbox 写入失败，且客户端随后重试同一裁决
- **THEN** 首次失败保留原状态，后续成功最多提交一次裁决及其副作用
