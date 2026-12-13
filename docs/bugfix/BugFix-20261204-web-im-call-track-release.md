# BF-20261204-WEB-98 通话提前挂断后的浏览器媒体释放

摄像头和麦克风采集完成后，旧的媒体控制器直到协商时调用 `addTrack` 才记录轨道。提前挂断因此可能漏掉仍在等待协商的轨道。

发起和接听方法在调用时接管流中的轨道。挂断会停止所有已接管的轨道。挂断后才交付的流会立即停止，异步协商恢复时也会重新检查通话状态。

三个单元回归先失败后通过。Chromium 使用仿真摄像头和麦克风核对两个轨道的真实停止状态，Chromium 和 WebKit 各以回环 TURN 复查中继与音视频 RTP。 [媒体释放回执](../../openspec/changes/standalone-web-im/evidence/local-web-call-track-release.json)
