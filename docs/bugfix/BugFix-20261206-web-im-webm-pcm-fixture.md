# BF-20261206-WEB-261 WebM 验收音频样本

兼容测试通过实时 AudioContext 产生音源。宿主音频时钟停住时，录制器仍可生成非空 WebM 容器。此次回归中 Chromium 的离线解码在旧样本上返回 `EncodingError`，用例此前会一直等待音频播放器。

测试用的 Chromium 通过 `MediaStreamTrackGenerator` 接收带时间戳的单声道 PCM。浏览器录制器继续产生原生 WebM/Opus。播放前用离线上下文解出音频并核对测试音信号。播放、关闭释放以及逐字节下载原件仍按原断言验证。 [Chromium 媒体轨道文档](https://developer.chrome.com/docs/capabilities/web-apis/mediastreamtrack-insertable-media-processing)

同机 Playwright WebKit 的输出时钟曾在独立 WAV 对照中停在 0 秒。录制输入独立于该时钟，实际播放仍由各引擎验收。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-webm-pcm-fixture.json)
