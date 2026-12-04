# F1 2.11 DD 校验验收

基于提交 `e26b9f7b` 在本机执行 `dd` 作业的两步检查。详细设计内部引用通过。使用工作流指定的 Mermaid CLI 11.4.2 和本机 Chrome，`core-flows.md` 的 11 张图均成功渲染，逐一验证 SVG 可解析且输出的 Markdown 引用可达。[工作流](../../.github/workflows/dd.yml) · [原始时序图](../detailed-design/sequences/core-flows.md)

在单独的 Markdown 副本中，把第一张图的 `autonumber` 指令替换成非法语句。Mermaid CLI 在第 2 行报告 `Parse error` 并以状态 1 退出。已复验 DD 作业的本地正反两种结果。GitHub Actions 的运行记录与报告验收仍由 F1 闸口任务跟踪。[任务清单](../../openspec/changes/f1-engineering-foundation/tasks.md)

在仓库根目录复跑。安装时可用 `PUPPETEER_SKIP_DOWNLOAD=true` 复用本机 Chrome，并通过 `PUPPETEER_EXECUTABLE_PATH` 指定其可执行文件。

```sh
node scripts/dd/dd-check.mjs
report_dir=$(mktemp -d)
npx --yes @mermaid-js/mermaid-cli@11.4.2 \
  -i docs/detailed-design/sequences/core-flows.md \
  -o "$report_dir/core-flows.md"
```
