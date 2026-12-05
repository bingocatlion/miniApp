# 原生应用视频压缩任务

生成合同复现 `Swift missing func setMediaProcessor(processor: PlatformMediaProcessor) throws`。构建器现在复用既有平台处理器接口，应用会话提供异步提交、查询和取消。任务记录归启动票据所有，跨票据无法查询，即使两张票据属于同一应用。 [接口与示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用视频任务)

编码器在后台执行，取消后不再发布结果。若原生编码器还在注册取消句柄，SDK 会继续发出取消请求，保留临时目录直到编码回执结束，再清理迟到的文件。成功结果必须来自 SDK 分配的沙箱路径且具有 MP4 签名，原文件的逐字节副本会被拒绝。Android 和 iOS 将每秒比特目标转换为编码器的整数 Mbps，并为应用任务关闭低码率直拷贝。 [本机任务合同](../../crates/mp-server/tests/support/native_account_video.rs)
