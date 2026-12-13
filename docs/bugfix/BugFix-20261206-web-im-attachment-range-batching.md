# BF-20261206-WEB-232 音视频范围读取减少文件连接建立

一个 150 万字节的播放区间原先触发六次 SDK 调用。现有 WASM 接口每次调用都建立专用认证文件连接，再在该连接上读取一个或多个 Wire2 片段。

Worker 仍先请求最多 256 KiB，后续按播放器读取进度请求最多 1 MiB。每个后续批次复用它的文件连接，SDK 仍以 256 KiB 为上限逐片校验。页面声明可接受的范围大小，旧页面没有声明时继续使用 256 KiB。

Chromium 与 Playwright WebKit 使用受控 SDK 核对同一个区间的三次调用及全部字节，模拟旧页面确认保留原上限。原生 SDK 合同使用受控文件传输，核对 1 MiB 请求拆为四个片段。第三个片段返回 404 时，整个批次失败并停止取片。真实私聊和群聊附件验收已扩大音频样本，待新版 WASM 验证。 [批量读取回执](../../openspec/changes/standalone-web-im/evidence/local-web-attachment-range-batching.json)
