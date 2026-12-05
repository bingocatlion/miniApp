# SDK PR 制品体积门禁

SDK 工作流此前单独检查控制台和 Web 宿主 WASM。Android 与 iOS 的测量脚本可在本机生成记录，PR 上没有任务执行这两项测量，也没有同次提交的六项汇总。回归先复现 SDK 工作流中缺少原生测量和汇总作业，超出 Android 预算 10% 的输入也无法令汇总失败。

`sdk-native-size` 分别执行非 IM Android ARM64 API 21 测量和 iOS 16 单架构 IPA 增量测量。`sdk-size` 汇总同次提交的原生和 WASM 报告。每项包含实测字节数、预算、阻断上限以及两种阈值的结果。缺少测量、提交不一致、构建范围不符或超过阻断上限均令作业失败。汇总写入本次作业的临时目录，失败时也上传生成的 JSON。 [工作流](../../.github/workflows/sdk.yml) [复验命令与预算](../detailed-design/migration/sdk-fork-plan.md#6-体积测量)

回归覆盖 Android 阻断上限的最后一个允许字节、超过一字节、API 下限与预算替换，以及缺失和过期的 WASM 报告。iOS 本机增量使用临时签名的单架构 IPA。正式分发体积由 Xcode App Thinning Size Report 验收。

```sh
node --test scripts/ci/source-workflows.test.mjs sdk/scripts/check-size-report.test.mjs
```
