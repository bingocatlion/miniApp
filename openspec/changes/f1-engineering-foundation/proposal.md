# Proposal

## Why

基座版 F 的六条泳道（服务端、身份、IM、SDK、宿主、控制台）要并行开工，必须先有统一的仓库、质量门禁和接口契约单源。DD 已把 262 个方法 ID 冻结在 `docs/detailed-design/api/catalog.md`，如果没有生成器，服务端路由、SDK 方法、TS 类型、权限码会各写一份，进入 MVP 后必然漂移返工。

## What Changes

- 建立 monorepo 布局：`crates/`（mp-server 及各域 crate）、`sdk/`、`web/apps` + `web/packages`、`db/`、`tools/`、`docs/adr/`，命名遵循 `docs/detailed-design/README.md`。
- 建立 CI 矩阵：`cargo fmt` / `clippy -D warnings` / `test`（默认 feature 与 `im`、`scylla-backend`、`search-*`、`analytics-*` 组合）、PG17 抛弃型测试库、`cargo-deny`（禁 sqlx、sea-orm、openssl-sys）、前端 build / typecheck / test、SDK 四目标编译。
- 由 `api/catalog.md` 生成 `docs/contracts/catalog.json`（含内容哈希 `contract_hash`；`contract_release_id` 在构建时由 git sha 与该哈希组合），并实现生成器 `scripts/gen-sdk.mjs`，产出：每个方法 ID 的 Rust handler trait 与 DTO、`mp-sdk-core::management` 方法、TS 类型、权限码常量、OpenAPI。
- 未实现的方法不挂载路由（请求返回框架默认 404 `ResourceNotFound`），生成器输出“已实现 / 未实现”覆盖率报告；不为未实现接口新增错误码，避免改动冻结的错误码词典。
- CI 漂移检查：catalog 与生成物不一致、`permissions.json` 与 catalog 不一致即失败。
- 建立 ADR 目录与模板；契约变更只能走 ADR（DD 冻结规则）。
- 研发规范落地：`feature/` 分支、AI-TDD（先红后绿、覆盖率门禁）、BugFixIndex、OpenSpec 流程。

泳道与工期：BE1 负责仓库骨架、catalog 解析与生成器（第 1–4 周，生成器在第 3 周达到 G1 可用）；BE3 负责 CI 基础作业（第 1–3 周，与 IM 迁入初期并行）。对应闸口 G1（第 3 周）。

不在范围：任何业务接口的实现（生成器只产骨架）。

## Capabilities

### New Capabilities
- `engineering/api-contract-catalog`：接口契约单源与代码生成——catalog 的结构、生成物种类、`contract_release_id`、漂移检查规则。
- `engineering/ci-quality-gates`：合并前必须通过的质量门禁——编译矩阵、测试与覆盖率、依赖审计、格式与 lint、权限覆盖校验。

### Modified Capabilities

（无，项目尚无已有 spec）

## Impact

- 新建仓库结构与 `.github/workflows/*`；参考 agent-code-platform 的 `.github/workflows/{rust,frontend,dd}.yml`、`deny.toml`、`lefthook.yml`、`AI-TDD.md`。
- 所有后续 change（f2–f8、MVP1–5）依赖本 change 的生成器与 CI。
- 退出标准对应 F 退出标准第 4 条：262 个方法 ID 都有生成的 handler trait、DTO 与 SDK 方法，覆盖率报告进 CI，漂移检查进 CI。
