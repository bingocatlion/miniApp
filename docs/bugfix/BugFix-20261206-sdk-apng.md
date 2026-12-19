# APNG 解码、透明度和逐帧时序

原生动画管理器此前把 APNG 字节交给 Lottie JSON 解析，三帧 APNG 回归在加载时返回 `1001`。复用 PNG 解码器读取子帧后，SDK 根据 `fcTL` 在完整画布上处理覆盖、Alpha 混合和处置，避免浮点量化把不透明底图变成半透明。播放器按源帧结束时间定位下一帧，支持定位、播放速度、循环和单次结束。 [解码实现](../../sdk/core/src/animation/apng.rs) [回归夹具](../../sdk/core/tests/fixtures/media/apng-variable-delay.png)

真实 APNG 对比完整 RGBA 像素，覆盖 50、150 和 25 毫秒的帧与背景处置。测试还覆盖 16 位灰度转 RGBA8、独立默认图像、损坏尾块、尺寸上限、被播放器引用的解码缓存及单次播放结束。WASM 中 APNG 加载与帧读取走内核，Lottie 适配器只收到 Lottie 帧。 [原生绑定回归](../../sdk/bindings-ffi/tests/host_foundation_test.rs) [WASM 回归](../../sdk/bindings-wasm/tests/animation_apng_test.rs)
