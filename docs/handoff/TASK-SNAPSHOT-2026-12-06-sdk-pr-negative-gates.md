# SDK 草稿 PR 门禁验收

F6 3.8 的同步等待检查与 F7 1.4 的生成物一致性检查均在 GitHub 草稿 PR 上检出故障。草稿分支只增加一处测试用同步等待调用和一处 Harmony 生成物改动。验收后已关闭 PR。 [草稿 PR](https://github.com/bingocatlion/miniApp/pull/4)

| 门禁 | 基线提交 `364dc855` | 草稿提交 `b10a79ff` |
| --- | --- | --- |
| F6 3.8 `sdk-static` | 实际扫描返回 `sdk-static: no block_on`。 [基线作业](https://github.com/bingocatlion/miniApp/actions/runs/47587414620/job/145885593868) | 扫描定位 `sdk/core/src/runtime.rs:244` 并以状态码 1 退出。 [草稿作业](https://github.com/bingocatlion/miniApp/actions/runs/47587759337/job/145886715087) |
| F7 1.4 `sdk-bridge-fixtures` | 81 个事件、21 个故障 fixture 及生成物一致性通过。 [基线作业](https://github.com/bingocatlion/miniApp/actions/runs/47587414620/job/145885593803) | 通过符号链接路径运行真实 `gen.mjs --check` 的用例报告 `sdk/bindings-harmony/ets/BridgeEvents.ets` 过期，作业以状态码 1 退出。 [草稿作业](https://github.com/bingocatlion/miniApp/actions/runs/47587759337/job/145886715058) |

负例作业检出了以基线和负例提交为父节点的 GitHub PR 临时合并提交 `e13d0d6`。实际工作分支重新执行三条检查命令均通过，两个探针文件也与基线一致。 [验收回执](../gates/evidence/sdk-pr-negative-gates-20261206/receipt.json)
