# F6 7.2 Android TGS 动态图层

Android 默认应用合成器可用 `kind: "tgs"` 添加动态贴纸。Lottie Android 根据轨道时间渲染透明矢量帧，支持素材偏移、循环和单次播放。图层沿用已有的变换关键帧与层级。 [小程序用法](../detailed-design/sdk/miniapp-js-api.md#android-tgs-动态素材) [问题记录](../bugfix/BugFix-20261206-android-tgs-composition.md)

Android API 34 模拟器通过 23 项设备测试。MP4 回读覆盖 TGS 动画像素、素材偏移、透明区、循环和单次播放的结束边界。失败任务验证了损坏 gzip 的错误码与草稿清理。SDK 与 Dimina Release 单元测试通过 76 项，另有 1 项既有跳过。Release AAR 已构建，Maven POM 声明 Lottie 6.7.1 运行依赖。 [回归测试](../../sdk/platforms/android/src/androidTest/kotlin/co/mp/sdk/MpAndroidImageCompositionTest.kt)

F6 维持 57/73。iOS TGS、WebM 动态素材及其余宿主端口继续跟踪，Android 真机待验证。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
