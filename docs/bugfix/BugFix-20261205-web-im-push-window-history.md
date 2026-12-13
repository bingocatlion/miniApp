# BF-20261205-WEB-158 重复通知跳转与浏览器返回

当已打开的网页重复收到相同消息地址时，两次 `pushState` 会写出相同的历史记录。真实 Chromium 回归中，首次跳转正确定位消息。第二次消息交付使历史条数从 3 增至 4。

应用核验 Worker 来源和通知地址后，若目标与当前 URL 完全相同，就保留原有记录。回归使用 Chromium Worker 的 `WindowClient.postMessage` 向真实登录页交付地址，确认可定位原消息，重复交付后返回一次即可回到会话列表。 [窗口跳转回执](../../openspec/changes/standalone-web-im/evidence/local-web-push-window-history.json)
