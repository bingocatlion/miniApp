# F6 Android ARM64 UniFFI 异步绑定体积优化

ARM64 Android 的 UniFFI 入口先将异步任务装箱，使返回相同 Rust 类型的方法共享轮询与取消代码。UniFFI 继续管理句柄、轮询、取消、返回值转换及释放。优化使用 UniFFI 0.28 的公开构造函数。 [绑定实现](../../sdk/bindings-ffi/src/uniffi_future.rs)

基于 `dec9933c`，同一组 `android,host`、Rust 1.96.0、NDK 27.2.12479018 及 API 21 体积配置，将剥离后的库从 **10,349,744** 降到 **10,031,368 字节**，减少 **318,376 字节（3.08%）**。链接图中名称包含 `RustFutureFfi` 的代码段从 433,460 降为 56,244 字节。`.text` 整体减少 192,896 字节。602 个动态导出、UDL、生成的 Kotlin 与 Swift 文件、动态依赖及 16 KiB LOAD 对齐一致。距离 6 MiB 上限仍差 3,739,912 字节。 [测量及验收回执](../gates/evidence/f6-android-uniffi-erasure-20261206/receipt.json)

对照与候选库均逐字节核对到签名 APK。API 34 模拟器分别通过 20 轮本机签名绑定与 SQLite 写后读。主线程最长 SDK 工作片段分别为 11.025 ms 和 10.156 ms，均低于 16 ms。

启用 `host,im,bundled-sqlite,rustls-tls` 的原生绑定测试通过 162 项，覆盖正常完成、取消时唤醒外部续程，以及 SDK 普通任务和已接受持久任务的取消语义。

重新构建 `android,host,im-group,animation` 的单 ABI ARM64 Release AAR。AAR 内的库为 18,796,864 字节，与签名测试 APK 中的库逐字节一致。1,069 个动态导出、UDL 和生成的 Kotlin 绑定与上一份 IM AAR 一致。API 34 上的两个独立 SDK 会话经本机 Auth 与 Wire2 双向互发两条、断线补齐五条，历史核对五条，PostgreSQL 日志位置连续为 1–7。 [IM 验收回执](../gates/evidence/f6-android-uniffi-erasure-20261206/receipt.json)
