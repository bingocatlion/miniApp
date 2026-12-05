# 小程序视频转码与轨道校验

签名会话调用 `MPMedia.transcode` 得到 9012 和 `not_implemented`。复用原生视频任务队列后，转码通过现有编码器回调传递独立操作标记。成功回执由平台从输出文件读取 H.264 或 HEVC 轨道和 AAC 音轨。缺少轨道回执或编码与请求不匹配时，SDK 以 9016 结束任务并回收临时目录。 [回归合同](../../crates/mp-server/tests/support/native_account_video.rs)

Apple 用 AVFoundation 把含 PCM 音轨的 MOV 导出为两种 MP4，并独立核对输出格式。Android 的测试夹具由合成视频帧和正弦波生成，保存为 6.1 KiB 的 HEVC＋AAC MP4。API 34 测试通过实际 `MediaCodec` 转成 H.264，再用 `MediaExtractor` 核对视频和音轨。Android 对当前编码器无法提供的格式明确返回 9016。 [Android 设备用例](../../sdk/platforms/android/src/androidTest/kotlin/co/mp/sdk/MpSdkInstrumentationTest.kt) [阶段快照](../handoff/TASK-SNAPSHOT-2026-12-05-f6-native-video-transcode.md)
