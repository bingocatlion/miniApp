# Android 应用视频合成按时间线导出

API 34 模拟器上的合成用例提交 HEVC＋AAC 素材，要求 H.264＋AAC，旧处理器返回了 HEVC＋AAC。启用 Media3 裁切后，封装器最初将请求的 250 ms 视频写成 200 ms。 [设备用例](../../sdk/platforms/android/src/androidTest/kotlin/co/mp/sdk/MpSdkInstrumentationTest.kt)

应用合成走 Media3 的裁切与画布效果，复用转码的导出线程。合成将请求时长传给 MP4 封装器，由它按指定结束时刻写入最后一帧的时长。发布前从草稿回读实际画布、时长和音视频轨道。超时会等待编码器释放草稿，然后回收未发布文件。 [Media3 封装实现](https://github.com/androidx/media/blob/1.4.1/libraries/transformer/src/main/java/androidx/media3/transformer/FrameworkMuxer.java) [阶段快照](../handoff/TASK-SNAPSHOT-2026-12-05-f6-android-video-composition.md)
