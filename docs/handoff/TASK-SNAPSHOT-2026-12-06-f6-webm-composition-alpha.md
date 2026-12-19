# F6 7.2 WebM RGBA 解码

可选 FFmpeg 后端现在使用 libvpx 读取带 Alpha 的 VP8／VP9 WebM 序列。合成器取得非预乘 RGBA 像素，保留透明区和半透明颜色。缺少对应解码器的构建对已声明透明度的轨道返回 `9016`。 [问题记录](../bugfix/BugFix-20261206-webm-composition-alpha.md)

两段合成 WebM 各读回两帧，核对透明区以及半透明像素的四个分量。修复前透明区读成不透明。测试使用本机编译的动态 LGPL FFmpeg 5.1.10 和 libvpx 1.15.2。`mp-sdk-core` 单测默认配置通过 221 项，`ffmpeg-linked` 配置通过 236 项，两套各有 2 项既有忽略。缓存测试默认使用仓库内 VP9 样本，也可通过 `MP_TEST_CUSTOM_EMOJI_WEBM` 指定本地输入。严格 Clippy 仍因已有源码告警失败，本次新增行没有诊断。 [回归测试](../../sdk/core/src/media/ffmpeg.rs)

F6 保持 57/73。iOS 和 Android 默认应用时间线的 WebM 接入、实际 MP4 导出及 PNG 预览透明度继续跟踪。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
