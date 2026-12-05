# F6 7.2 原生应用图片压缩

Swift 和 Kotlin 宿主可通过 `AppSession.media()` 对应用沙箱内的 JPEG、PNG 或 WebP 等比缩放和编码。SDK 验证 `media` 能力、输入上限和虚拟路径。生成文件保存在应用临时目录，返回新的虚拟路径、尺寸和字节数。 [绑定文档与示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用图片压缩)

本地 Auth 与 Docker 实库合同从同一张透明 PNG 生成三种格式。测试读回文件，验证 80×40 输入缩到 20×10、格式签名、字节数和透明通道，并核对原图、无效输入、目录逃逸、反向映射失败时的清理与解绑后拒绝。 [实库合同](../../crates/mp-server/tests/support/native_account_virtual_files.rs)

本地实库套件通过 23 项并保留 5 项既有跳过，Rust 内核通过 221 项单测和 16 项桥接验收。原生 FFI 通过 159 项单测和 6 项宿主合同。Swift 示例通过类型检查，Android Release 通过 57 项单测并保留 1 项既有跳过，仪器测试 Kotlin 源码通过编译。WASM 的 `media,updates` 组合通过编译检查。

F6 为 57/73。7.2 继续跟踪媒体任务提交、查询、取消、平台视频编码器和其他宿主端口。原生图片 API 已可供受信宿主使用，小程序桥接继续跟踪。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
