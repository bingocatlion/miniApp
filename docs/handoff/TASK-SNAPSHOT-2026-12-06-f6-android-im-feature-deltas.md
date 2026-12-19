# F6 Android IM 与 P2P 的 SDK 体积增量

同源的非 IM ARM64 库为 **10,031,368 字节**，高于 6 MiB 预算。IM＋群组增加 **8,669,568** 字节，P2P 增加 **421,656** 字节，Iroh 增加 **5,520,968** 字节，动画增加 **88,336** 字节。四项实测都超出各自设计估值允许的区间，汇总保留数值并返回失败。 [实测回执](../gates/evidence/f6-android-im-feature-deltas-20261206/receipt.json)

SDK 体积作业现在按 API 21 和同一 ARM64 发布配置比较可选能力。Android 原生绑定当前把 IM 与群组编入同一库，`im-group` 对照非 IM 宿主并使用两项设计估值之和。P2P 从这份 IM 库开始比较，Iroh 从无 Iroh 的 P2P 库开始比较。另外保留动画与非 IM 宿主的比较。 [测量方法](../detailed-design/migration/sdk-fork-plan.md#6-体积测量)

每份本机制品由测量脚本核对 ARM64 架构、16 KiB LOAD 对齐及应用绑定、IM 和 P2P 所需的公开导出。SDK 工作流为三个新增变体分别产出报告。汇总需要相同的源码版本、NDK、Rust、SQLite 预处理参数、链接选项和 Release 配置。缺少先决制品或超出估值上下各 20% 的闭区间时，门禁失败并留存报告。 [SDK 工作流](../../.github/workflows/sdk.yml)

P2P 与 Iroh 两份制品的 UDL 一致。Iroh 在保留 P2P 全部动态导出的同时增加 `blake3_compress_in_place_portable`。汇总器和工作流的 26 项本机测试通过。本轮重建和汇总验收范围为 Android，完整六产物的同源汇总由 SDK 工作流执行。

IM 链接图中有一个 2,008,040 字节的只读段，与嵌入的 Protobuf 描述符大小相同。同一 `protoc` 省略源码位置与注释时生成 617,106 字节的描述符。逐项解码比对表明四份文件仅 `SourceCodeInfo` 存在差异。这一对照针对描述符文件，尚未作为 SDK 构建变更测量。
