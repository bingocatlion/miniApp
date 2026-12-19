# F1 SDK 与前端源码门禁

F1 6.2 已移除 SDK core、WASM 和平台前端的骨架豁免。前端缺少必需应用时，发现步骤返回 1 并给出缺失路径。清单齐全时仍自动发现新增平台应用。SDK 两个检查步骤按 Cargo 的实际结果退出。

- RED 分别运行缺租户清单和缺 SDK core 的回归。原工作流步骤均以 0 退出。
- GREEN 运行 `node --test scripts/ci/*.test.mjs`，53 项通过。复核两个 workflow 的 YAML 及当前仓库的前端矩阵。
- F1 6.2 的余项是 Harmony 阻断门禁。F7 10.5 仍需完成 HAR 构建、双目标与 Hvigor 测试接线。GitHub 的 `frontend` 和 `sdk` workflow 目前是 `disabled_manually`，本阶段验证在本机执行。

[缺陷回归及命令](../bugfix/BugFix-20261205-f1-source-gates.md)
