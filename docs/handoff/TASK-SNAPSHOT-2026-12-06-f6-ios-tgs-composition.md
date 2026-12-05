# F6 7.2 iOS TGS 动态图层

iOS 默认应用合成器支持 `kind: "tgs"`。已签名下载的素材由 Lottie 离屏生成透明矢量帧，再交给 Core Image 合成。导出沿用图片图层的层级和变换关键帧，也支持素材偏移、循环与单次播放。 [小程序用法](../detailed-design/sdk/miniapp-js-api.md#tgs-动态素材) [问题记录](../bugfix/BugFix-20261206-ios-tgs-composition.md)

iOS 27.2 模拟器通过 10 项合成测试，macOS 通过 46 项，另有 3 项既有跳过。TGS 用例读取输出 MP4 像素，检查透明区、素材偏移、循环、单次播放、位置关键帧和纵向坐标。损坏 gzip 返回 `9016`，未发布草稿。测试使用 SHA-256 已核验的 Lottie 4.3.4 本机依赖缓存。SwiftPM 发布暂存通过 4 项测试，CocoaPods 清单通过解析检查。 [回归测试](../../sdk/platforms/ios/Tests/MpSdkTests/MpIOSPlatformMediaCompositionTests.swift)

F6 保持 57/73。WebM 动态素材和其余宿主端口继续跟踪。iOS 真机与 CocoaPods 集成构建仍待验证。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
