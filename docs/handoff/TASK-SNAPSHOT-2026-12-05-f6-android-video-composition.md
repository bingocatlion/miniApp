# F6 7.2 Android 默认视频合成

配置沙箱解析器的 Android Dimina 宿主现在默认接入 Media3 合成。小程序可裁切一条主视频轨，指定横屏或竖屏播放画布，输出 H.264 MP4。源 AAC 可以保留，其他可解码音轨可转为 AAC，也可输出静音视频。草稿通过轨道、时长及尺寸校验后才发布。 [宿主配置](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用视频合成) [小程序示例](../detailed-design/sdk/miniapp-js-api.md#7-mpmedia)

Android API 34 模拟器通过 13 项设备测试，合成用例实际回读 250 ms、320×240 的 H.264／AAC，并比较解码画面的亮度确认裁切位置。还验证了 240×320 竖屏、AMR 转 AAC、静音和超时清理。Android SDK 与 Dimina 的 Release 单元测试共通过 76 项，保留 1 项既有跳过。 [设备用例](../../sdk/platforms/android/src/androidTest/kotlin/co/mp/sdk/MpSdkInstrumentationTest.kt) [问题记录](../bugfix/BugFix-20261205-android-video-composition.md)

F6 维持 57/73。继续跟踪 Android 外部音轨和可选帧率、iOS 和 Android 图层，以及 7.2 的其余宿主端口。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
