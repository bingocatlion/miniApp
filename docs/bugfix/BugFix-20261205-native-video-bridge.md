# 小程序视频压缩桥接与任务订阅

签名会话在原生桥调用 `MPMedia.compressVideo` 得到 9012，原生 `MediaClient` 已能提交同一能力。媒体流只监听票据结束，因此补齐提交入口后还需要把状态送达指定任务的订阅。 [回归合同](../../crates/mp-server/tests/support/native_account_video.rs)

原生桥复用 `MediaClient` 提交、查询和取消。原生状态变化唤醒票据对应的媒体流，每个逻辑订阅从关联任务读取当前快照，使用自己的序号。查不到任务时，查询和取消统一返回 1002。旧版本登记的空闲媒体订阅继续接收票据结束通知。原生桥用 `SdkError.record().code` 提取规范错误，避免旧兼容数值将 `NotFound` 和参数错误折叠成 1000。 [桥协议](../detailed-design/sdk/ext-bridge-protocol.md#mpmedia-cmedia)

本机 Docker 实库合同覆盖快任务完成后订阅、同一回调的多任务状态、另一张票据的隔离、显式取消、脱敏失败、关闭票据和清理迟到输出。Chrome 使用新编译的 WASM 验证原生专属入口按契约返回 `not_compiled`。 [阶段快照](../handoff/TASK-SNAPSHOT-2026-12-05-f6-native-video-bridge.md)
