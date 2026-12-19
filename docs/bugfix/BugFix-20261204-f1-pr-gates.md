# PR 证据、分支与 ADR 门禁

`pr-check` 的旧表达式把下一节标题误算作空白证据段的内容。现在按 Markdown 标题边界读取 RED 和 GREEN，兼容 LF、CRLF 和模板注释。`branch-name` 增补了设计规定的 `fix/<slug>` 与 `release/<x.y>`。 [质量门禁设计](../detailed-design/ops/cicd-and-migrations.md)

`adr-check` 读取从合并基点到当前提交的 Git 差异。改动受控路径时，只有新增的 accepted ADR 能直接满足条件。编辑已有 ADR 时，需要在 PR 描述中引用 accepted ADR。 [ADR-0004](../adr/0004-adr-process.md)

三项新增回归先失败后通过。隔离 Git PR 事件验证 `wip-x`、`update stuff`、空白 RED 以及无 ADR 的 catalog 改动分别失败。相应正例通过。生成物漂移探针在独立检出修改一份 TS 文件，`gen-sdk.mjs --check` 以非零状态退出并列出完整路径。GitHub Actions 的探针运行仍待验收。 [回归测试](../../scripts/ci/pr-rules.test.mjs) · [工作流](../../.github/workflows/dd.yml)
