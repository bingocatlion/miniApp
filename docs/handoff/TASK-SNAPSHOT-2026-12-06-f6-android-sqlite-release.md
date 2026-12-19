# F6 Android ARM64 SQLite 发布配置

Android ARM64 Release AAR 与体积测量共用一份 SQLite 配置，关闭 SDK 自有数据库未使用的 FTS3、FTS5、RTree 和 DBSTAT。调用方可用 `LIBSQLITE3_FLAGS` 指定另一组参数，显式传空值可复跑上游默认构建。构建回归先复现 Release 调用未收到 ARM64 默认参数，修复后核对了默认值、自定义值、空值及其余两个 ABI 的调用。 [测量与复跑方法](../detailed-design/migration/sdk-fork-plan.md#6-体积测量)

在 `63b77196` 的 SDK 源码上，Rust 1.96、NDK 27.2、API 21 和相同体积参数测得非 IM 库从 **10,012,200** 降至 **9,746,112 字节**，减少 **266,088 字节**。新库保留 SQLite 线程安全，去除了五项扩展编译标记。602 个动态导出、UDL、动态依赖和 16 KiB LOAD 对齐一致。 [原始对照](../gates/evidence/f6-android-sqlite-release-20261206/control-size.json) · [原始测量](../gates/evidence/f6-android-sqlite-release-20261206/candidate-size.json)

Android API 34 模拟器先用对照 APK 建立签名会话并写入 20 个 Store 键，再以同包名原位升级。两次仪器运行复用同一 Auth 夹具和 App 命名空间。候选版在写入前逐条读回旧数据库的 20 个键，再完成 20 次写读。主线程最长 SDK 片段分别为 6.450 ms 和 8.796 ms。并发编译期间对照首测记录为 16.586 ms，超出 16 ms 门禁，最终测试在编译结束后串行执行。 [升级回执](../gates/evidence/f6-android-sqlite-release-20261206/receipt.json)

标准 IM AAR 内的 ARM64 SDK 库为 17,099,640 字节，与签名仪器 APK 中的库逐字节一致。Debug 和 Release 的 Kotlin 单测各通过 58 项，各有 1 项既有跳过。实际 Auth、Wire2 与 Docker PostgreSQL 双宿主通过两条在线消息、五条断线补齐、历史读取和持久位置 1–7 校验。工作流和体积汇总通过 27 项，Android 打包工具通过 13 项。临时 APK、ADB 映射和容器已回收。 [AAR 与 IM 回执](../gates/evidence/f6-android-sqlite-release-20261206/receipt.json)

非 IM 库还需减少 3,454,656 字节才能达到 6 MiB。F6 11.1 的整体体积和 feature 增量继续验收。 [OpenSpec 清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
