---
status: accepted
date: 2026-10-30
contracts: [migration/backend-copy-plan.md]
changes: [f1-engineering-foundation, f2-server-skeleton, f3-identity-base, f6-consoles]
---
# ADR-0008 产品品牌名定为 Owl

- 状态：已接受（2026-10-30）
- 来源：用户决定“项目品牌名字叫 Owl”

## 背景

架构文档把 `mp-platform` 写为“工作名”，品牌字符串、TOTP 发行方、Webhook User-Agent、OpenAPI 标题都沿用了工作名。`backend-copy-plan.md` §7 规定上游品牌词替换为 `mp-platform`。

## 决定

1. 对外品牌名为 **Owl**。用户可见的名称一律用 Owl：控制台与官网标题、文档标题、OpenAPI `info.title`（`Owl API`）、TOTP 发行方（`MFA_ISSUER` 默认 `Owl`，URI `otpauth://totp/Owl:{username}?issuer=Owl&secret=…`）、Webhook `User-Agent: Owl-Webhook/1`、README。
2. 技术标识不变：crate 前缀 `mp-`、PG schema `mp_*`、角色 `mp_*`、令牌前缀 `mp*_`、请求头 `X-MP-*`、环境变量 `MP_*`、Redis 前缀 `mp:`、JWT `iss`（`mp-platform`）、`permissions.json` 的 `$schema` 标识、`package.json` 包名。这些值出现在契约、数据与 SDK 中，改名只增加迁移成本，对用户不可见。
3. `backend-copy-plan.md` §7 的品牌字符串替换目标改为 `Owl`。`brand-check` 继续只禁止上游品牌词，不检查 `mp-` 前缀。

## 不选的方案

- 技术前缀一并改为 `owl`：契约（catalog、schema、令牌前缀、错误信封）与已生成的 SDK / OpenAPI 全部变化，f1 已冻结的生成物需整体重做；收益只在源码可读性。

## 影响的文件

`docs/mp-platform-架构与产品文档.source.md`（及其 HTML）、`docs/detailed-design/README.md`、`docs/detailed-design/migration/backend-copy-plan.md` §7、`docs/detailed-design/services/mp-identity.md`（TOTP、`MFA_ISSUER`）、`docs/detailed-design/services/mp-notify.md`（User-Agent）、`openspec/changes/f3-identity-base/specs/identity/console-auth/spec.md`、`scripts/contract/gen-openapi.mjs` 与生成的 `docs/contracts/openapi.json`。
