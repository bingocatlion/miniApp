# F6 7.2 Android WebM 动态图层

Android 默认应用时间线现可用 `kind: "webm"` 引用已授权的 VP8 或 VP9 文件。Media3 复用 SDK 的 PNG 帧与逐帧时间戳，支持素材偏移、透明度、循环和单次播放。平台上传白名单需允许 `video/webm`。 [调用示例](../detailed-design/sdk/miniapp-js-api.md#webm-动态素材) [问题记录](../bugfix/BugFix-20261206-android-webm-composition.md)

API 34 模拟器的 25 项设备用例中，24 项通过，1 项因缺少既有视频夹具跳过。实际 MP4 回读覆盖非等间隔采样、半透明混合、裁切与播放结束。越出暂存目录的文件路径返回 `9016`，未发布视频。SDK 与 Dimina 的 Release 单元测试共 76 项通过、1 项既有跳过。ARM64 Release AAR 的内置库与重新编译的 Rust 解码制品哈希一致，Maven POM 通过检查。 [设备回归](../../sdk/platforms/android/src/androidTest/kotlin/co/mp/sdk/MpAndroidImageCompositionTest.kt)

F6 保持 57/73。授权上传、签名下载及帧暂存已由本地 Docker 合同验证，Android MP4 回读使用独立的已知 PNG 时间表。真机与同一次授权下载到 Android 导出的全链路继续跟踪。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
