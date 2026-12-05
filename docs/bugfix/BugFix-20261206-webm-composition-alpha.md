# WebM RGBA 帧保留透明度和颜色

FFmpeg 默认 VP8 和 VP9 解码器从测试片段输出的透明区 Alpha 为 255。WebM 将颜色和 Alpha 编码在独立的块数据中，容器通过 `AlphaMode` 声明透明数据。SDK 在 RGBA 序列解码入口针对这类轨道选用 `libvpx` 或 `libvpx-vp9`。缺少对应解码器时返回 `9016`。对 YUVA 解码结果直接做 RGBA 转换，避免重复去预乘使半透明像素增亮。 [WebM Alpha 格式](https://wiki.webmproject.org/alpha-channel) [FFmpeg libvpx 解码](https://ffmpeg.org/doxygen/5.1/libvpxdec_8c_source.html) [SDK 解码器](../../sdk/core/src/media/ffmpeg.rs)

回归片段由两张 16×16 的合成 RGBA 图生成。每张左半部的 Alpha 为 0，右半部的 Alpha 为 128，两张右半部 RGB 分别为 `(88, 36, 156)` 和 `(38, 142, 78)`。用 FFmpeg 5.1.10 与 libvpx 1.15.2 以 10 fps 编码为 `yuva420p`。VP8 禁用自动参考帧并使用 CRF 4，VP9 采用无损编码。SDK 对两种编解码格式读取两帧，断言透明区和半透明区的四个通道。 [VP8 样本](../../sdk/core/tests/fixtures/media/alpha-vp8.webm) [VP9 样本](../../sdk/core/tests/fixtures/media/alpha-vp9.webm)

缓存集成测试默认使用仓库内的 VP9 样本。设置 `MP_TEST_CUSTOM_EMOJI_WEBM` 可重测已有本地 WebM 文件。此次验证覆盖 `ffmpeg-linked` 的 RGBA 解码与缓存路径。iOS 和 Android 默认应用时间线的 WebM 接入、PNG 预览的透明度及旧派生缓存继续跟踪。 [缓存集成测试](../../sdk/core/src/file/tests.rs)
