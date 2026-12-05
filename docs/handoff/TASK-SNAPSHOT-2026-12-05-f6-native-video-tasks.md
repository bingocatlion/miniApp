# F6 7.2 原生应用视频任务

Swift 和 Kotlin 宿主可注册既有平台视频编码器，从 `AppSession.media()` 提交 MP4 压缩，按当前启动票据查询和取消任务。输出文件位于应用沙箱，原文件的逐字节副本会被拒绝。任务取消或票据关闭后，SDK 请求编码器停止并清理迟到输出。 [绑定与调用示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用视频任务)

本机 Docker 实库套件通过 25 项，保留 5 项既有跳过。新增签名票据合同验证提交和取回结果、同应用不同票据隔离、拒绝原样复制、取消、票据关闭与清理。另用真实 Apple AVFoundation 编码器把 640×360 视频重编码为 426×238 的 MP4，核对尺寸、字节变化及封面生成。 [实库合同](../../crates/mp-server/tests/support/native_account_video.rs)

原生 FFI 159 项单测和 6 项宿主合同通过。Android Release 58 项单测通过，保留 1 项既有跳过，仪器测试 Kotlin 源码通过编译。视频任务状态当前报告待处理和终止进度，目标码率按平台编码器的整数 Mbps 向上取整。

F6 为 57/73。7.2 继续跟踪视频转码与合成、小程序视频桥接和其余宿主端口。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
