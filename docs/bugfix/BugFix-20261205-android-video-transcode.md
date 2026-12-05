# Android HEVC 与 AAC 转码

Android API 34 模拟器从合成 MP4 回读 H.264 视频与 AMR 音轨。旧处理器调用显式 HEVC 转码时返回 9016，因为当时只支持输出 AVC 并复制现有 AAC 音轨。 [设备回归](../../sdk/platforms/android/src/androidTest/kotlin/co/mp/sdk/MpSdkInstrumentationTest.kt)

显式转码使用 Media3 Transformer 1.4.1，选择请求的编码并禁用格式回退。系统编码器须接受目标格式。即使视频目标编码与输入相同，导出仍需报告视频编码器。AMR 等非 AAC 输入转换时还需报告音频编码器。SDK 从 MP4 回读轨道和数量后生成回执。 [桥接契约](../detailed-design/sdk/ext-bridge-protocol.md#mpmedia-cmedia) [Media3 构建配置](https://github.com/androidx/media/blob/1.4.1/libraries/transformer/build.gradle)

回归测试覆盖导出开始前取消，修正了取消时对终态标志的反向判断。开始和取消在同一条导出 Looper 排队，关闭时等待媒体资源释放，任务失败后清理本次输出。 [Android 导出实现](../../sdk/platforms/android/src/main/kotlin/co/mp/sdk/media/nativecompressor/AndroidVideoExport.kt)
