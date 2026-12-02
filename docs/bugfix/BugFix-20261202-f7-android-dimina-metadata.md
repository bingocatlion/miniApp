# BF-20261202-F7-02 · Dimina v1.8.0 与 Android SDK 旧 Kotlin 工具链

发布的 Dimina v1.8.0 AAR 含 Kotlin 2.4 元数据，最低编译 SDK 为 35。原 Android SDK 的 Kotlin 1.9 编译器读取该 AAR 时拒绝元数据，即使 Kotlin 文件没有引用 Dimina 接口。

Dimina 依赖放进独立的 Java Android library 子项目，直接使用公开 JVM 接口。原平台 SDK 维持现有 Kotlin 工具链。适配器以 suspend ABI 排队执行现有 SDK 方法，应用自己提供 Dimina 容器。Gradle 的 Debug 与 Release JVM 测试及 Release AAR 构建通过。容器订阅生命周期、完整桥错误和 Android BR-06 性能采样由 F7 后续任务验证。

集成后复验独立 SDK 的发布任务图，确认普通 `test` 会遍历 Gradle 子模块。适配模块改为通过自身任务路径或 `mp.android.dimina` 显式载入。SDK 默认测试和发布继续使用原来的 Android SDK，Dimina 测试入口使用 Android SDK 36。
