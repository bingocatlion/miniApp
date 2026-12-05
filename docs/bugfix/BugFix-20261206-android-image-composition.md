# Android 应用视频合成支持静态图片图层

包含 `image` 轨的应用时间线曾以 `9016 sdk.media_unsupported` 结束。Android 默认处理器现在先把主轨适配到输出画布，再通过 Media3 的 `BitmapOverlay` 和 `OverlayEffect` 合成静态图片。纹理复用已解码的图片像素，混色使用直通 alpha。图层按 `z_index` 和请求顺序放置，多于七张图层时依次执行多个效果批次。 [Android 实现](../../sdk/platforms/android/src/main/kotlin/co/mp/sdk/media/nativecomposition/AndroidImageCompositionLayers.kt) [Media3 1.4.1 源码](https://github.com/androidx/media/blob/1.4.1/libraries/effect/src/main/java/androidx/media3/effect/OverlayShaderProgram.java)

Android API 34 的导出回读使用带 200 毫秒素材偏移的竖屏请求。测试逐帧核对透明 PNG 的方向、图层显隐、跨批次叠放、线性变换及保持区间。原生能力探测同步声明应用图片轨。 [设备回归](../../sdk/platforms/android/src/androidTest/kotlin/co/mp/sdk/MpAndroidImageCompositionTest.kt)

在 250 毫秒 HEVC 裁切探测中，MP4 容器时长为 250 毫秒，最后一个视频样本的 PTS 为约 167 毫秒。图片效果按实际输出帧运行。指定帧率阶段需同时核对裁切尾部的样本时间，确保覆盖图层切换点。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
