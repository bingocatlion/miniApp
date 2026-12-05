# iOS 应用视频合成支持 TGS 动态图层

应用视频合成此前会向合法 TGS 轨返回 `9016`。iOS 默认处理器从 SDK 暂存的 gzip JSON 生成 Lottie 矢量帧，将解压大小限制在 8 MiB，并将透明帧交给 Core Image 合成。素材时钟处理裁切偏移、循环与结束时间。图层的变换、层级和透明度复用图片轨逻辑。 [TGS 帧渲染器](../../sdk/platforms/ios/Sources/MpSdk/NativeMedia/IOSTgsCompositionFrames.swift)

离屏渲染跳过了 `LottieAnimationView` 的默认布局。构造图层时显式按动画画布设置根图层的 `frame`，否则通过导出器读取到的贴纸区域全是透明像素。SwiftPM 与 CocoaPods 固定在支持现有 iOS 12 最低版本的 Lottie 4.3.4。 [上游图层实现](https://github.com/airbnb/lottie-ios/blob/4.3.4/Sources/Public/Animation/LottieAnimationLayer.swift) [上游 SwiftPM 清单](https://github.com/airbnb/lottie-spm/blob/4.3.4/Package.swift)

回归从输出 MP4 解码 RGB 像素，验证透明区、素材偏移、循环、单次播放结束和变换关键帧。另验证损坏 gzip 返回 `9016`、未留下草稿，以及能力探测返回 `tgs`。 [回归测试](../../sdk/platforms/ios/Tests/MpSdkTests/MpIOSPlatformMediaCompositionTests.swift)
