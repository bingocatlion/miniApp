# F6 SDK 品牌门禁接入验收

F6 1.4 要求 SDK 源码没有上游品牌残留，并由 CI 实际扫描。现有检查器和允许清单已经覆盖 SDK，但它们的唯一工作流入口位于手动停用的 `rust.yml`。

在 `sdk.yml` 加入独立的 `sdk-brand-check` 作业。它执行共享的六项门禁用例及完整源码扫描。`sdk/` 依旧复用检查器现有的 Vben 专属规则和上游品牌规则。

- 新工作流合同在接入前因缺少作业而失败。接入后，工作流合同与扫描器合同共 16 项通过。
- 跟踪的 SDK 文件没有命中三种旧品牌，实际共享命令返回 `brand-check: clean`。
- 远端 `sdk-brand-check` 在提交 `b8d3493d7c86034eea999e221acd33192bfffccd` 上通过全部六项门禁用例，实际扫描返回 `brand-check: clean`。F6 1.4 已验收。 [远端作业](https://github.com/bingocatlion/miniApp/actions/runs/47587899719/job/145887180846)

[SDK 工作流](../../.github/workflows/sdk.yml) · [共享扫描器](../../scripts/ci/brand-check.mjs)
