# F6 7.2 Android 合成帧率与裁切尾帧

Android 应用视频合成支持 `output.fps`。导出器按固定输出时间取样，再渲染图片轨。MP4 发布前核对实际样本数和所有时间戳。裁切时解码所需的重排序参考帧，250 毫秒 HEVC 片段回读恢复 8 个样本，末样本位于约 233 毫秒。小程序 JS 同步转发帧率。 [小程序用法](../detailed-design/sdk/miniapp-js-api.md#7-mpmedia) [问题记录](../bugfix/BugFix-20261206-android-composition-clock.md)

Android API 34 模拟器通过 21 项设备测试。250 毫秒片段在 1、24、29、60、240 fps 分别回读 1、6、8、15、60 个样本，并验证升帧图层、尾帧画面和固定帧率下的 AAC 混音。SDK 与 Dimina Release 单元测试通过 76 项，另有 1 项既有跳过。小程序 JS 通过 29 项测试与类型检查。 [帧率回归](../../sdk/platforms/android/src/androidTest/kotlin/co/mp/sdk/MpSdkInstrumentationTest.kt) [音频回归](../../sdk/platforms/android/src/androidTest/kotlin/co/mp/sdk/MpAndroidAudioCompositionTest.kt)

F6 维持 57/73。TGS／WebM 动态素材和其余宿主端口继续跟踪，Android 真机待验证。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
