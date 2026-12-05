# iOS 应用视频合成支持静态图片图层

包含 `image` 轨的应用时间线原先返回 `9016`。初版使用 `AVVideoCompositionCoreAnimationTool`，macOS 能通过回归测试。iOS 27.2 模拟器执行同一请求时在 QuartzCore 的 IOSurface 分配中触发 `SIGTRAP`，两项图层用例均导致测试进程退出。

应用时间线含图片轨时由 `AVVideoCompositing` 从解码帧开始渲染。指令保存主轨画布变换和已解码的单帧图片。Core Image 按输出时间取样关键帧并按层级合成，AVFoundation 继续执行音频混合与 MP4 导出。宿主探测在 `app_session` 中声明图层及其支持的插值。 [帧合成器](../../sdk/platforms/ios/Sources/MpSdk/NativeMedia/IOSImageVideoCompositor.swift) [Apple 帧请求接口](https://developer.apple.com/documentation/avfoundation/avvideocompositing/startrequest(_:))

回归从导出的 H.264 视频中解码指定帧，验证图层出现与消失、PNG 像素透明度、图层透明度、叠放顺序、线性移动、保持、缩放及旋转。同时覆盖竖屏素材的方向烘焙、留边及指定帧率。 [测试](../../sdk/platforms/ios/Tests/MpSdkTests/MpIOSPlatformMediaCompositionTests.swift)
