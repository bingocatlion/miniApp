# ADR 目录

设计冻结（2026-10-30）后，任何对 `docs/detailed-design` 契约文件（`_conventions/`、`db/`、`api/catalog.md`）的修改都必须先在这里登记 ADR，再同步修改契约、`docs/contracts/catalog.json` 生成物与受影响的 OpenSpec change。

| 编号 | 标题 | 状态 | 日期 |
|---|---|---|---|
| 0001 | IM 凭据设备会话路径、服务端 P2P 保留、推送凭据归属 | 已接受 | 2026-10-30 |
| 0002 | 分区表主键、RLS 覆盖缺口、沿用表清单 | 已接受 | 2026-10-30 |
| 0003 | 设备证书形态、分发面租户挂起策略、设备挑战错误码 | 已接受 | 2026-10-30 |
| 0004 | 契约变更只走 ADR | 已接受 | 2026-10-30 |
| 0005 | catalog HTTP 列规范化 | 已接受 | 2026-10-30 |
| 0006 | 运营面角色以角色种子表为准 | 已接受 | 2026-10-30 |

模板：`0000-template.md`（front-matter 必填 `status`、`date`）。格式由 `scripts/ci/adr-lint.mjs` 校验。
