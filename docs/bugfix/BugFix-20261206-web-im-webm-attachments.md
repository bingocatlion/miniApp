# BF-20261206-WEB-236 WebM 录音和视频无法预览

浏览器能录制和播放 WebM，但共享附件识别器只覆盖已有的图片、音频及 MP4 签名。WebM 上传后使用 `application/octet-stream`，客户端按普通附件展示。修复前，协议用例的音频类型断言复现了这一行为。

SDK 和文件网关现在按 EBML 文档类型识别 WebM，再读容器的轨道类型。含视频轨道时使用 `video/webm`，纯音频时使用 `audio/webm`。识别同时支持尺寸已知和浏览器录制常见的未知尺寸 Segment。容器不明确或轨道元数据无效时按普通下载处理。 [WebM 容器规范](https://www.webmproject.org/docs/container/) [EBML 规范](https://www.rfc-editor.org/rfc/rfc8794.html)

较早的 SDK 会继续把 WebM 作为普通文件发送，已入库对象保持其原类型。浏览器使用自己的解码能力决定是否可预览。新版 SDK 与旧网关的回执兼容由 [BF-20261206-WEB-238](BugFix-20261206-web-im-webm-upload-receipts.md) 跟踪。

协议测试覆盖纯音频、音视频混合、未知尺寸 Segment、非 WebM EBML、截断元数据及任意内容。Chromium 和 Playwright WebKit 的附件查看器使用 Chromium 实际录制的 VP8 视频和 Opus 音频检验播放及原件下载。
