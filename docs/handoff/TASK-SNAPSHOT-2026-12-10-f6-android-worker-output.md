# F6 Android 原生绑定任务调度减重

绑定内部装箱工作任务的返回值，使不同返回类型共用 Tokio 调度代码。运行时在原绑定恢复类型，固定线程任务继续在目标线程创建非 `Send` future。启用群聊的原生绑定库测试 163 项通过，包括并发返回不同类型、普通调用取消和持久任务在等待者取消后完成。 [实现](../../sdk/bindings-ffi/src/runtime.rs)

以 `defc2f94` 为基线，Android API 21 ARM64 非 IM 库剥离后从 **9,746,112** 降至 **9,396,880 字节**，减少 **349,232 字节（3.58%）**。链接图的 Tokio `raw::poll` 代码项由 267 降至 145，`.text` 减少 168,632 字节。两组使用同一 Android NDK、Rust、SQLite 选项和编译参数。602 个动态导出的名称、UDL、动态依赖和 16 KiB LOAD 对齐一致。 [测量回执](../gates/evidence/f6-android-worker-output-20261210/receipt.json)

本机 Android API 34 模拟器安装两份签名 APK。两份 APK 的 Kotlin 代码和资源相同，只有原生库和签名按制品替换。原位升级后，候选版读回既有 20 个 SQLite 键，再完成 20 次签名绑定和写后读。基线与候选在主线程执行的最长 SDK 片段分别为 9.743 ms、10.369 ms，均低于 16 ms。

候选基础 IM 库为 **15,505,840 字节**，931 个动态导出与现有基础 IM 夹具对应。签名 APK 通过独立 Auth、`mp-im-gateway`、Docker PostgreSQL 和 Redis 双账号合同，在线互发 2 条，重连补齐 5 条，历史与持久位置 1–7 一致。首次运行使用了默认测试包名，按制品清单换成隔离测试包后通过。

F6 仍为 67/73。非 IM ARM64 库距离 6 MiB 预算还有 3,105,424 字节，基础 IM 相对非 IM 库增加 6,108,960 字节，仍高于 2,400,000 字节的增量上界。 [OpenSpec 清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
