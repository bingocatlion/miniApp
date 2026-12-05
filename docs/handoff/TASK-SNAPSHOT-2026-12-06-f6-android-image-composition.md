# F6 7.2 Android 图片图层合成

Android 默认宿主支持在应用 MP4 合成中添加静态图片轨。图层按输出画布、轨道时间和层级显示，位置、缩放、旋转和不透明度支持线性或保持关键帧。原生能力探测在 `app_session` 中返回图层支持范围。 [小程序调用示例](../detailed-design/sdk/miniapp-js-api.md#图片图层) [宿主支持范围](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用视频合成)

Android API 34 模拟器通过 19 项设备测试。导出回读覆盖透明 PNG、带素材偏移的竖屏画布、八张图层的跨批次叠放，以及关键帧位置和变换。SDK 与 Dimina Release 单元测试合计通过 76 项，另有 1 项既有跳过。 [设备回归](../../sdk/platforms/android/src/androidTest/kotlin/co/mp/sdk/MpAndroidImageCompositionTest.kt)

F6 维持 57/73。Android 指定帧率、短裁切尾部样本、TGS／WebM 动态素材及其余宿主端口继续跟踪。本阶段在本机模拟器验收，Android 真机待验证。 [问题记录](../bugfix/BugFix-20261206-android-image-composition.md) [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
