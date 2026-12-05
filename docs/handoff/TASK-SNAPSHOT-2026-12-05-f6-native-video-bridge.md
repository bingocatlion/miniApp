# F6 7.2 小程序视频压缩桥接

Android 和 iOS 的 Dimina 宿主在配置沙箱解析器时装配本平台视频编码器。小程序的 `sdk.media.compressVideo` 提交原生 MP4 压缩，`MPMedia` 负责跟踪状态、取回结果和取消任务。订阅首先交付当前任务状态，支持编码在监听注册前完成。取消或票据关闭后，迟到输出会被清理。 [桥协议](../detailed-design/sdk/ext-bridge-protocol.md#mpmedia-cmedia) [JS 示例](../detailed-design/sdk/miniapp-js-api.md#7-mpmedia)

本机 PostgreSQL、Redis 与签名启动票据合同通过 26 项，5 项保留既有跳过。新合同覆盖同一物理流中多个任务的独立序号、同应用不同票据的查询和订阅隔离、脱敏失败、任务取消及关闭票据。测试使用可控的编码回调验证晚到输出，真实 Apple AVFoundation 重编码由前一阶段单独验收。 [签名会话合同](../../crates/mp-server/tests/support/native_account_video.rs) [编码器验收](TASK-SNAPSHOT-2026-12-05-f6-native-video-tasks.md)

Android SDK 和 Dimina Release 单测共 76 项通过，保留 1 项既有跳过。iOS Dimina 模块通过 arm64 和 x86_64 模拟器目标编译。小程序 JS 28 项测试和类型检查通过，Chrome 校验 81 项桥事件，其中 43 项经 Dimina Worker，38 项直接经浏览器 WASM 宿主。这轮移动端验证覆盖宿主接线，真实设备上的小程序视频发送和播放还需验收。

F6 进度仍为 57/73。7.2 继续跟踪视频转码、视频合成和其余宿主端口。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
