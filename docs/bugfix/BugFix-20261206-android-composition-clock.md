# Android 应用合成修复裁切尾帧并支持指定帧率

250 毫秒 HEVC 裁切最初只含 0 至约 167 毫秒的六张图片。Media3 遇到第一个时间戳超过裁切终点的参考帧便结束输入，随后到达的 B 帧未送入解码器。现在 SDK 按解码顺序读取必要的参考帧，在图像送入编码器前排除区间外画面，原音轨仍按请求范围裁切。设备回读确认恢复约 200 和 233 毫秒的视频样本，末帧亮度与源文件约 433 毫秒处一致。 [Media3 裁切实现](https://github.com/androidx/media/blob/1.4.1/libraries/exoplayer/src/main/java/androidx/media3/exoplayer/source/ClippingMediaPeriod.java#L306) [设备回归](../../sdk/platforms/android/src/androidTest/kotlin/co/mp/sdk/MpSdkInstrumentationTest.kt)

指定帧率后，两个缓存纹理按输出时间选择源图像。降帧时略过部分源图像，升帧时重复最近的已解码图像，然后再采样图层。29 fps 在系统的默认视频时间基上曾出现累积舍入。固定帧率封装使用可整除显示间隔和毫秒终点的视频轨时间基，发布前逐一检查实际 MP4 样本，允许最多 2 微秒的时间戳转换误差。 [帧时钟](../../sdk/platforms/android/src/main/kotlin/co/mp/sdk/media/nativecomposition/AndroidCompositionVideoClock.kt) [封装器](../../sdk/platforms/android/src/main/kotlin/co/mp/sdk/media/nativecompressor/AndroidCadenceMuxer.kt)

小程序 `sdk.media.compose` 把 `output.fps` 随原有输出字段转发。设备回归覆盖重复画面上的短时图层、29 fps 与外部 AAC 混音，以及缩短片段的样本时间和画面。 [小程序桥接回归](../../sdk/miniapp-js/tests/tasks.test.ts)
