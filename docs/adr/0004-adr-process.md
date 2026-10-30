---
status: accepted
date: 2026-10-30
contracts: []
changes: [f1-engineering-foundation]
---
# ADR-0004 契约变更只走 ADR

## 背景

`docs/detailed-design` 于 2026-10-30 冻结。契约文件（`_conventions/`、`db/schema.md`、`db/state-machines.md`、`db/rls-exempt.json`、`api/catalog.md`）及其生成物 `docs/contracts/**` 是服务端、SDK、前端共同的单一来源，直接修改会让三端失去一致。

## 决定

1. 修改上述受控路径的 PR 必须新增一份 `status: accepted` 的 ADR，或在 PR 描述中引用已存在的 accepted ADR。CI 作业 `adr-check` 执行此规则。
2. ADR 文件名 `NNNN-<slug>.md`，四位连续编号；front-matter 必须含 `status`（`proposed | accepted | superseded`）与 `date`。`adr-lint` 校验格式。
3. ADR 被接受后，同一 PR 内修改契约、重新生成 `docs/contracts/**`，并更新受影响的 OpenSpec change。

## 后果

契约变化有据可查；生成物与契约始终同步。编号说明：ADR-0001～0003 在本流程建立前已于 2026-10-30 登记，本 ADR 取下一个编号。

## 影响的契约文件

无（流程性 ADR）。
