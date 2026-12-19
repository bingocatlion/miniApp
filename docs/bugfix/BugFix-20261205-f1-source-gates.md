# SDK 与前端源码缺失检查

F 退出复核要求已交付的 SDK 和平台前端强制执行质量检查。前端发现步骤缺少租户清单时仍返回 0，并发布少一个应用的矩阵。SDK core 和 WASM 的检查步骤各有一条骨架回退，能在 Cargo 检查前返回 0。

前端先核对 developer、operations、tenant 和 website 的已跟踪清单，再按既有方式扫描仓库中的平台应用。清单缺失返回 1 并打印路径。下游任务通过 `needs` 等待发现成功。SDK core 和 WASM 检查直接调用 Cargo，失败交给 workflow shell 处理。

运行 `node --test scripts/ci/source-workflows.test.mjs` 可复验。测试执行工作流中的实际 shell，并用临时 Git 仓库核对前端矩阵。SDK 测试模拟目标 crate 缺失时的 Cargo 失败，覆盖两个工作流步骤。修复前两个负向探针均观察到退出码 0，修复后三项回归通过。 [阶段回执](../handoff/TASK-SNAPSHOT-2026-12-05-f1-source-gates.md)
