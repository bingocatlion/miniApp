# iOS 应用视频合成按时间线导出

以 2 秒、640×360 的合成输入请求裁切为 0.5 秒、320×240，旧处理器输出 2 秒、640×360，且所取位置仍是裁切前的暗画面。替换外部音轨的请求因仅支持单视频轨而返回 9016。 [回归用例](../../sdk/platforms/ios/Tests/MpSdkTests/MpIOSPlatformMediaCompositionTests.swift)

应用专用导出用 `AVMutableComposition` 构造真实裁切区间，按画布渲染视频并烘焙方向。AVFoundation 根据时间线放置音轨，应用增益和淡入淡出，将音频混至一条 AAC 轨。文件在任务目录内先写草稿，回读确认时长、H.264、AAC 和精确尺寸后发布。超时请求停止导出并等待完成回调，再清理草稿。 [阶段快照](../handoff/TASK-SNAPSHOT-2026-12-05-f6-ios-video-composition.md)
