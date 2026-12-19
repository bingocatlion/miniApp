# F6 7.2 原生应用沙箱路径

Swift 和 Kotlin 宿主可以在启动前接入 Dimina 的 `VirtualPathResolver`。应用会话按票据批准的能力，把虚拟路径和应用沙箱内的现有文件互相转换。SDK 共享桥的路径校验，检查真实文件归属，并要求反向转换指回同一个文件。 [接口和调用示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用沙箱路径)

本机 Auth 和分发签发的票据用于验证自定义虚拟路径前缀、带空格路径往返、跨应用拒绝、沙箱外符号链接和错误反向映射。测试同时检查缺少能力和解绑后拒绝调用宿主解析器。 [实库合同](../../crates/mp-server/tests/support/native_account_virtual_files.rs)

本地实库套件通过 22 项，保留 5 项既有跳过。原生 FFI 159 项单测、6 项宿主合同及 Android Release 57 项单测通过。Android 仪器测试 Kotlin 源码完成编译，WASM 的 `file,updates` 组合通过检查。Swift 用静态库运行，验证建立 SDK 前可注册解析器，建立后拒绝替换。Cargo 调试动态库仍有已有的 Mach-O 字符串表对齐问题。 [历史 Apple 制品记录](../bugfix/BugFix-20261202-native-sdk-management-paths.md)

F6 为 57/73。7.2 继续跟踪 `MediaClient`、平台编码器注入和其余宿主端口。小程序桥和媒体处理还需接入这套沙箱路径校验。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
