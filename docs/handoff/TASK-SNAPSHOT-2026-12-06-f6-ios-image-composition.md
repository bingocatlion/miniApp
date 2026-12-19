# F6 7.2 iOS 图片图层合成

iOS 默认宿主支持在应用 MP4 合成中添加多个静态图片轨，按画布、轨道时间和层级渲染。关键帧可线性改变位置、缩放、旋转和不透明度，也可保持当前值。原生探测通过 `app_session` 返回图层能力。 [小程序调用示例](../detailed-design/sdk/miniapp-js-api.md#ios-图片图层) [宿主支持范围](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用视频合成)

iOS 27.2 模拟器执行 8 项合成测试。macOS Swift 套件通过 44 项，另有 3 项既有跳过。解码 H.264 输出核对了显示时段、像素透明度、叠放和关键帧，也覆盖带图层的竖屏素材、留边和帧率。 [合成回归](../../sdk/platforms/ios/Tests/MpSdkTests/MpIOSPlatformMediaCompositionTests.swift) [问题记录](../bugfix/BugFix-20261206-ios-image-composition.md)

F6 维持 57/73。Android 图片图层与指定帧率、动态素材及其余宿主端口继续跟踪。本阶段使用本机模拟器和 macOS，iPhone 真机待验证。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
