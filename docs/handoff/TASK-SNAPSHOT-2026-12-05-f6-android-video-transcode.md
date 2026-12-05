# F6 7.2 Android 视频转码

Android 的原生 `MediaClient.transcodeVideo` 与小程序 `sdk.media.transcode` 支持输出 H.264／HEVC，并将设备可解码的非 AAC 音轨转换为 AAC。设备需要提供请求的编码器。Android 当前接受单条视频轨与最多一条音轨。Media3 导出在专用 Looper 执行，最终回读 MP4 轨道和编码，文件只有通过校验才会被 SDK 发布。 [绑定和桥接约定](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用视频任务)

本机 Android API 34 模拟器通过 3 项设备测试。用合成 H.264＋AMR 输入实测 HEVC＋AAC 和 H.264＋AAC，验证请求与输入视频编码相同时仍调用编码器。另验收 HEVC＋AAC 转 H.264＋AAC、拒绝未支持目标和开始前取消不创建输出。 [设备用例](../../sdk/platforms/android/src/androidTest/kotlin/co/mp/sdk/MpSdkInstrumentationTest.kt)

Android SDK 与 Dimina Release 单测共通过 76 项，1 项既有视频夹具测试仍跳过。生成的 Maven POM 声明 Media3 Transformer 1.4.1 运行时依赖。所有设备测试使用本机只读模拟器。 [研发记录](../bugfix/BugFix-20261205-android-video-transcode.md)

F6 维持 **57/73**。7.2 还包含视频合成及其他宿主端口。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
