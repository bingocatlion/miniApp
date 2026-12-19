# F6 8.3 APNG 动画验收

应用继续从 `AppSession.media().animation()` 获取绑定于启动票据的管理器。APNG 用同一接口读取元数据、首帧和逐帧回放，支持 Alpha 混合、处置、局部帧、定位以及单次播放。播放按源文件逐帧计时，循环模式由播放器选项决定。解码保持每个管理器 32 MiB 的原始像素预算。 [绑定说明](../detailed-design/sdk/bindings.md) [问题记录](../bugfix/BugFix-20261206-sdk-apng.md)

Swift 和 Kotlin/JVM 用本机实际原生制品读回相同的 RGBA 像素和帧位置。动画开启和关闭时的 FFI 测试分别通过 94 和 93 项，关闭时生成的 Swift 和 Kotlin 均无 `AnimationManager`。无 IM 的 WASM 在 Node 通过 APNG 用例，核对首帧、200 毫秒处的第三帧和 Lottie 适配器的调用隔离。 [原生测试](../../sdk/bindings-ffi/tests/host_foundation_test.rs) [WASM 测试](../../sdk/bindings-wasm/tests/animation_apng_test.rs)

核心套件通过 452 项，51 项沿用既有忽略设置。APNG 测试覆盖非等间隔播放、透明度、默认图像、16 位输入、交错子帧、数据损坏、尺寸和缓存上限。F6 进度为 58/73，8.3 已完成。 [测试夹具](../../sdk/core/tests/fixtures/media/apng-variable-delay.png) [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
