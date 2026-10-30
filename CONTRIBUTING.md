# 贡献指南

## 必读

- 测试纪律：[AI-TDD.md](AI-TDD.md)。先红后绿，PR 描述必须有 `## RED` 与 `## GREEN` 证据段。
- 设计权威：[docs/detailed-design/README.md](docs/detailed-design/README.md)。契约文件（`_conventions/`、`db/`、`api/catalog.md`）已冻结，修改必须先登记 [ADR](docs/adr/README.md)。
- 缺陷登记：所有 `fix:` 提交更新 [BugFixIndex.md](BugFixIndex.md)。

## 分支

- 工作分支一律 `feature/<change-或任务>-<短描述>`，例如 `feature/f1-catalog-parser`。缺陷修复用 `feature/fix-<短描述>`。
- `master` 受保护：只接受 squash 合并的 PR，需 1 人批准，CODEOWNERS 覆盖的路径需对应负责人批准，全部阻断作业为绿。

## 提交信息

使用 Conventional Commits：`<type>(<scope>): <subject>`，`type` ∈ `feat | fix | refactor | test | docs | chore | ci | perf | build`。`scope` 用 change 名或模块名，例如 `feat(f1): parse catalog tables`。

## OpenSpec 流程

1. 新需求或契约变化先建 change：`/opsx:propose` 产出 proposal、specs、design、tasks。
2. 实施：`/opsx:apply <change>`，按 tasks 顺序推进，每完成一项勾选并写明验证结果。
3. 完成：评审通过后 `/opsx:archive <change>`，把 delta specs 合入 `openspec/specs/`。

## 生成物

`docs/contracts/`、`crates/mp-contract/src/generated/`、`sdk/core/src/management/generated/`、`sdk/console-sdk/src/generated/` 由 `pnpm gen:contract` 生成，禁止手改；改接口只改 `docs/detailed-design/api/catalog.md`（附 ADR），再重新生成。
