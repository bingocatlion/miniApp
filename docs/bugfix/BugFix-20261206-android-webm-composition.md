# Android 应用视频合成支持透明 WebM

默认 Android 合成器此前对合法的 WebM 轨返回 `9016`。应用时间线现在声明 `app_session.webm_frame_source: "sdk_png_v1"`，与 iOS 共用 SDK 的 VP8／VP9 解码和暂存协议。Media3 以输出帧时间叠加素材，按 WebM 自身的时间戳取样，支持素材偏移、循环和单次播放。PNG 复用原有的非预乘 Alpha 纹理解码路径。 [Android 帧采样](../../sdk/platforms/android/src/main/kotlin/co/mp/sdk/media/nativecomposition/AndroidWebMCompositionFrames.kt) [共享解码](../../sdk/core/src/media/webm.rs)

宿主在读帧前校验时间戳顺序和 PNG 的规范路径。单次播放结束后返回透明帧。指向暂存目录之外的帧返回 `9016`，导出器未发布输出。 [Android 回归](../../sdk/platforms/android/src/androidTest/kotlin/co/mp/sdk/MpAndroidImageCompositionTest.kt)

API 34 模拟器从实际 MP4 回读非等间隔帧、裁切后颜色、半透明混合及循环。Android Release ARM64 制品使用共享 Rust 解码器。授权下载及 WebM 暂存由本地服务合同独立验证。 [本地签名素材合同](../../crates/mp-server/tests/support/native_account_files.rs) [调用示例](../detailed-design/sdk/miniapp-js-api.md#webm-动态素材)
