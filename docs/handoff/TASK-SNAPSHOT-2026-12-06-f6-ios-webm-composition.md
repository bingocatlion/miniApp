# F6 7.2 iOS WebM 动态图层

iOS 默认应用合成器接入 VP8／VP9 WebM。Rust 解码器保留颜色、Alpha 和逐帧时间戳。读取阶段复用授权素材并准备 PNG，iOS 随输出帧时钟采样，继续使用现有的图层变换。默认原生构建无需 FFmpeg。 [小程序用法](../detailed-design/sdk/miniapp-js-api.md#webm-动态素材) [问题记录](../bugfix/BugFix-20261206-ios-webm-composition.md)

本地 Docker 的上传、授权下载、暂存合同通过。合同启用 `video/webm` 的 MIME 白名单，并验证宿主收到原始 WebM 和 PNG 时间表、任务完成后清理暂存。iOS 27.2 模拟器通过 11 项视频合成测试，macOS 通过 47 项、另有 3 项既有跳过。Swift 用例在已知 PNG 时间表上执行 MP4 导出，读回非等间隔帧、素材偏移、半透明像素、循环和单次播放。Rust 用例直接解码仓库内 VP8／VP9 样本。 [签名下载合同](../../crates/mp-server/tests/support/native_account_files.rs) [Swift 回归](../../sdk/platforms/ios/Tests/MpSdkTests/MpIOSPlatformMediaCompositionTests.swift)

Rust 核心的默认配置通过 224 项，`ffmpeg-linked` 配置通过 239 项，两套各有 2 项既有忽略。原生 FFI 的 iOS ARM64 模拟器目标通过编译检查。WASM 媒体依赖树没有引入原生 WebM 解码器。严格 Clippy 仍受已有告警阻塞，本次新增行没有诊断。

F6 保持 57/73。Android WebM 接入、iOS 真机及同一次测试中的签名下载到 Swift 导出继续跟踪。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
