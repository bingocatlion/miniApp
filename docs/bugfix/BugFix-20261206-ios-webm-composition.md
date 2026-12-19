# iOS 应用视频合成支持透明 WebM

iOS 默认合成器曾对 WebM 轨返回 `9016`。SDK 使用原生 Rust 的 Matroska、VP8、VP9 和像素转换模块解析颜色和 Alpha，然后生成逐帧 PNG 和微秒时间表。SDK 仅在宿主声明该输入格式时准备帧，原始签名素材仍交给宿主。相同文件的多条轨复用一次解码。iOS 用 Core Image 在输出时钟选择素材帧，应用裁切、循环、关键帧及透明度。 [WebM Alpha 格式](https://wiki.webmproject.org/alpha-channel) [SDK 素材准备](../../sdk/core/src/media/webm.rs) [第三方许可](../../sdk/core/THIRD_PARTY_NOTICES.md)

正常入口在启动票据授权下载后将 WebM 和派生 PNG 放入任务私有目录。任务退出时保留输出并清理暂存。上传入口继续按照 `file_content_types` 控制 MIME，使用 WebM 的环境需要允许 `video/webm`。 [本地签名下载合同](../../crates/mp-server/tests/support/native_account_files.rs) [小程序用法](../detailed-design/sdk/miniapp-js-api.md#webm-动态素材)

核心测试直接解码仓库内真实 VP8／VP9 文件，并读回 PNG 的透明区与半透明像素。Swift 测试使用内容已知的非等间隔帧，从实际 MP4 读取对应像素，验证素材偏移、循环、单次播放和半透明混合。 [Swift 回归](../../sdk/platforms/ios/Tests/MpSdkTests/MpIOSPlatformMediaCompositionTests.swift)
