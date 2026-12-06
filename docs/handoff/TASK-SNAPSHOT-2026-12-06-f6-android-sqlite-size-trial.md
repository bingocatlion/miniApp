# Android API 21 宿主库的 SQLite 体积对照

在 `07179876` 上使用同一 Rust、NDK 27.2、API 21 链接器和 `android,host` 构建两个完整非 IM 制品。对照库为 11,133,088 字节。实验构建关闭 SQLite FTS3、FTS5、RTree 和 DBSTAT，剥离符号后的库为 10,867,000 字节，节省 266,088 字节（2.39%）。其中 `.text` 减少 192,832 字节。 [SQLite 编译选项](https://sqlite.org/compile.html)

两份制品的 602 个动态导出、过滤后的 UDL、动态依赖与 16 KiB LOAD 对齐一致。两个独立 APK 内的库均与测量制品逐字节相同。在本机 API 34 ARM64 模拟器和隔离 PostgreSQL 上，两版均通过真实签名启动及 20 轮绑定、SQLite 写入和读回。SDK 主线程最长分段分别为 5.56 ms 和 5.93 ms。测试完成后清理了实验应用。 [构建与设备回执](../gates/evidence/f6-android-sqlite-size-trial-20261206/receipt.json)

本轮证据适用于独立构建实验。候选库距 6 MiB 预算仍差 4,575,544 字节。F6 11.1 继续跟踪正常发布配置、剩余体积与逐 feature 的增量门禁。
