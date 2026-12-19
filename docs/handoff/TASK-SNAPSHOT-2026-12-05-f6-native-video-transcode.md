# F6 7.2 原生视频转码

小程序 `sdk.media.transcode` 与 Swift、Kotlin 的 `MediaClient.transcodeVideo` 共享原启动票据的异步任务，可查询、订阅和取消。发出 MP4 编码请求后，SDK 按平台回读的轨道校验格式。错误回执保留稳定代码，失败或取消的任务不发布文件。 [桥协议](../detailed-design/sdk/ext-bridge-protocol.md#mpmedia-cmedia) [绑定示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用视频任务)

本机 AVFoundation 将带 PCM 音轨的 MOV 分别转为 H.264＋AAC 和 HEVC＋AAC，使用 AVFoundation 重新读取输出轨道。iOS 宿主通过 arm64 与 x86_64 模拟器目标编译。Android API 34 模拟器通过实际 `MediaCodec` 将合成 HEVC＋AAC 输入转为 H.264＋AAC，并用 `MediaExtractor` 验证结果。Android 当前沿用已是 AAC 的音轨，HEVC 输出和非 AAC 音轨转码继续跟踪。 [Android 仪器测试](../../sdk/platforms/android/src/androidTest/kotlin/co/mp/sdk/MpSdkInstrumentationTest.kt)

本机 Docker 实库合同通过 27 项，保留 5 项既有跳过。新合同覆盖 H.264／HEVC 参数、默认值、无音轨、错轨拒绝、任务取消和文件清理。Rust 核心与桥接测试共通过 237 项，FFI 单测和生成合同通过 93 项，小程序 JS 通过 28 项。Chrome 的 Dimina Worker 与浏览器 WASM 宿主共同验收 81 项桥事件。 [实库合同](../../crates/mp-server/tests/support/native_account_video.rs)

F6 维持 57/73，7.2 继续跟踪其余 Android 转码能力、视频合成及其他宿主端口。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
