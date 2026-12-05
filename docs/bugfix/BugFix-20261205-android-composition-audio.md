# Android 外部音轨替换与混音

API 34 的真实合成用例曾因外部音轨返回 9016。接通 Media3 音频序列后，解码波形显示 Android 参考 AAC 编码器在成品开头增加约 43 ms 的延迟，并使部分淡出落在导出范围之外。小程序 JS 的独立回归也复现了 `compose` 丢弃 `audio_codec` 和 `audio_mix_policy`。 [设备测试](../../sdk/platforms/android/src/androidTest/kotlin/co/mp/sdk/MpAndroidAudioCompositionTest.kt) [JS 任务测试](../../sdk/miniapp-js/tests/tasks.test.ts)

每条外部音轨由独立的 Media3 序列处理。起始静音把音轨放到指定时刻，以解码后的 PCM 帧应用裁切尾界、音量与淡入淡出。序列末尾留出静音让编码器输出延迟数据。封装时依据已报告的完整 AAC 帧延迟或 Android 参考编码器的延迟去掉起始编码包，再把音轨限制在视频结束时刻。 [Media3 1.4.1 音频序列](https://github.com/androidx/media/blob/1.4.1/libraries/transformer/src/main/java/androidx/media3/transformer/AudioGraphInput.java) [Android MP4 结束时刻](https://developer.android.com/reference/android/media/MediaMuxer#writeSampleData(int,%20java.nio.ByteBuffer,%20android.media.MediaCodec.BufferInfo))

SDK 从发布后的 AAC 解码并回读波形，核对替换区间以及原声和两条外部音轨在重叠期间的频率成分。导出完成或超时后回收临时静音片段。小程序按桥协议转发 `audioCodec` 与 `audioMixPolicy`。 [阶段快照](../handoff/TASK-SNAPSHOT-2026-12-05-f6-android-composition-audio.md)
