# Android 应用视频合成支持 TGS 动态图层

合法的 TGS 轨此前在构建 Android 合成计划时返回 `9016`。应用处理器采用 Lottie Android 渲染实际矢量帧，在 Media3 输出帧的时钟上采样，并复用静态图片轨的画布变换、层级和透明混合。解包沿用 SDK 动画素材的 8 MiB 解压上限。SDK 的 Maven 声明提供 Lottie 渲染依赖，AndroidX 视图依赖由宿主控制。 [TGS 帧渲染器](../../sdk/platforms/android/src/main/kotlin/co/mp/sdk/media/nativecomposition/AndroidTgsCompositionFrames.kt) [TGS 格式](https://core.telegram.org/stickers#animated-stickers-and-emoji)

回归使用原始绘制的 60 fps TGS 图形。在同一个导出内渲染循环和单次播放两条轨道，读取实际 MP4 的 RGB 像素，核对源偏移、矢量颜色变化、透明区和结束时间。另覆盖损坏的 gzip 返回 `9016`，以及原生能力探测。 [设备回归](../../sdk/platforms/android/src/androidTest/kotlin/co/mp/sdk/MpAndroidImageCompositionTest.kt)
