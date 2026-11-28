# BF-20261128-66 · 日志字段表与 OAuth 契约同步

变更前的提交可复现 `log-fields.json` 的 hash 和字段清单落后于 catalog。主生成器输出的回归断言也报告缺失这张日志字段表。

`node scripts/gen-sdk.mjs` 改用本次解析得到的 catalog 同步生成日志字段表。`--check` 同时核对这份产物。校验新增的 PKCE `code_verifier` 为 D、`username` 为 B。

12 项契约和日志脚本测试通过，两个生成检查通过。受限脱敏和真实 PG17 回归通过 449 项，其中 3 项为凭据泄漏集成合同。全量脚本测试剩余基线 PostgreSQL 迁移的 expand-only 检查失败。
