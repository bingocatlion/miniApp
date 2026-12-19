# F6 7.2 iOS 默认视频合成

iOS Dimina 在装配沙箱解析器时注册应用合成处理器。主视频可按素材时间裁切，以申请的画布与帧率输出 H.264，原始显示方向烘焙到帧。可导出静音片段、保留源音轨、替换一条外部音轨或混合多条音轨。外部音频按轨道时间定位，可应用音量与淡入淡出。 [宿主配置](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用视频合成) [小程序示例](../detailed-design/sdk/miniapp-js-api.md#7-mpmedia)

实际视频帧与 PCM 回读测试覆盖裁切区间、黑边、旋转、输出帧率、AAC 音频的区间与增益、音轨叠加及超时清理。iOS 27.2 的 iPhone 16 模拟器通过 5 项合成测试，macOS Swift 套件通过 41 项，保留 3 项既有跳过。Dimina 宿主通过 arm64 与 x86_64 模拟器目标编译。临时文件在平台出口经过校验才发布到当前应用的任务目录。 [回归用例](../../sdk/platforms/ios/Tests/MpSdkTests/MpIOSPlatformMediaCompositionTests.swift) [问题记录](../bugfix/BugFix-20261205-ios-video-composition.md)

F6 维持 57/73。图层渲染、Android 默认宿主合成和其余 7.2 宿主端口继续跟踪。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
