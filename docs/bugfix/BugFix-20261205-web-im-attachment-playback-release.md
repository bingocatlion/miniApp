# BF-20261205-WEB-160 退出附件预览后媒体继续播放

Chromium 的真实音频预览在关闭后仍显示 `paused = false`、`readyState = 4`，脱离页面的播放器继续持有原 Blob 地址。仅释放地址无法清空已经加载的媒体。

播放器卸载时主动暂停、移除媒体源并重置已加载状态。验证覆盖主动关闭以及读取能力撤回时的播放结束、旧地址失效和键盘焦点恢复。 [播放结束回执](../../openspec/changes/standalone-web-im/evidence/local-web-attachment-playback-release.json)
